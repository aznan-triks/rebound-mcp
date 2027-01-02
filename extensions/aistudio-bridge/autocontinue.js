/* global document, window, location, MutationObserver, CSSStyleSheet, getComputedStyle */
(function (root, factory) {
  const api = factory();
  if (typeof module === 'object' && module.exports) {
    module.exports = api;
  }
  if (root) {
    root.ReboundAutoContinue = api;
    // Firefox content scripts: `globalThis` and `window` are two objects, and the other scripts read `window`.
    if (typeof window !== 'undefined' && window !== root) window.ReboundAutoContinue = api;
    if (typeof window !== 'undefined' && typeof document !== 'undefined') {
      api.autoBoot();
    }
  }
})(typeof globalThis !== 'undefined' ? globalThis : this, function () {
  'use strict';

  const AUTOCONTINUE_VERSION = '3.69.0';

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

  function shouldYieldAutoContinueMount(opts) {
    const o = opts || {};
    const hasCdp = Boolean(o.hasCdpBridge);
    const existingOwner = String(o.existingOwner || '').trim();
    const existingVer = String(o.existingVer || '').trim();
    const existingHasCdp = Boolean(o.existingHasCdp);
    const hostConnected = Boolean(o.hostConnected);
    const curVer = String(o.currentVersion || AUTOCONTINUE_VERSION).trim();
    if (existingOwner && hostConnected) {
      // Never let a non-CDP extension instance displace an active CDP-backed instance.
      if (!hasCdp && existingHasCdp) return true;
      // Same transport class: yield whenever existing version is equal or newer.
      if (hasCdp === existingHasCdp && existingVer && compareSemver(existingVer, curVer) >= 0) {
        return true;
      }
    }
    if (o.sameWorldMounted && !(hasCdp && !existingHasCdp)) {
      const sameWorldVer = String(o.sameWorldVersion || '').trim();
      if (sameWorldVer && compareSemver(sameWorldVer, curVer) >= 0) {
        return true;
      }
    }
    return false;
  }

  function extractCarryoverAutoState(rawState, currentUrl) {
    if (!rawState) return null;
    let parsed = null;
    if (typeof rawState === 'string') {
      try { parsed = JSON.parse(rawState); } catch { return null; }
    } else if (typeof rawState === 'object') {
      parsed = rawState;
    }
    if (!parsed || typeof parsed !== 'object') return null;
    const prevUrl = String(parsed.boundConversationUrl || '').trim();
    if (prevUrl && currentUrl && !isSameConversationUrl(prevUrl, currentUrl)) {
      return null;
    }
    return {
      enabled: Boolean(parsed.enabled),
      maxConsecutive: parsed.maxConsecutive !== undefined ? normalizeTurnCap(parsed.maxConsecutive, DEFAULT_CONFIG.maxConsecutive) : undefined,
      autoAllow: typeof parsed.autoAllow === 'boolean' ? parsed.autoAllow : undefined,
      continueMode: (parsed.continueMode === 'until_done' || parsed.continueMode === 'cues_only') ? parsed.continueMode : undefined,
      safeMode: typeof parsed.safeMode === 'boolean' ? parsed.safeMode : undefined,
      shieldProfile: typeof parsed.shieldProfile === 'string' && parsed.shieldProfile.trim() ? normalizeShieldProfile(parsed.shieldProfile) : undefined,
      jitterMaxSec: Number.isFinite(Number(parsed.jitterMaxSec)) ? Math.max(0, Math.min(60, Math.round(Number(parsed.jitterMaxSec)))) : undefined,
      hourlyCap: Number.isFinite(Number(parsed.hourlyCap)) ? Math.max(0, Math.min(500, Math.round(Number(parsed.hourlyCap)))) : undefined,
      promptPreset: typeof parsed.promptPreset === 'string' && parsed.promptPreset.trim() ? normalizePromptPreset(parsed.promptPreset) : undefined,
      minDelaySec: Number.isFinite(Number(parsed.minDelaySec)) ? Math.max(0, Math.min(300, Math.round(Number(parsed.minDelaySec)))) : undefined,
      consecutiveCount: Number.isFinite(Number(parsed.consecutiveCount)) ? Math.max(0, Math.round(Number(parsed.consecutiveCount))) : 0,
      sessionWrapUpSent: Boolean(parsed.sessionWrapUpSent),
      boundConversationUrl: prevUrl,
    };
  }

  function normalizeExternalAutoConfig(raw) {
    if (!raw || typeof raw !== 'object') return {};
    const out = {};
    const rawEnabled = raw.enabled !== undefined
      ? raw.enabled
      : (raw.autoContinue !== undefined ? raw.autoContinue : raw.auto_continue);
    if (typeof rawEnabled === 'boolean') out.enabled = rawEnabled;

    const rawMax = raw.maxConsecutive !== undefined
      ? raw.maxConsecutive
      : (raw.maxTurns !== undefined ? raw.maxTurns : raw.max_turns);
    if (rawMax !== undefined && rawMax !== null && rawMax !== '') {
      out.maxConsecutive = normalizeTurnCap(rawMax, DEFAULT_CONFIG.maxConsecutive);
    }

    const rawAllow = raw.autoAllow !== undefined ? raw.autoAllow : raw.auto_allow;
    if (typeof rawAllow === 'boolean') out.autoAllow = rawAllow;

    const rawMode = raw.continueMode !== undefined ? raw.continueMode : raw.continue_mode;
    if (typeof rawMode === 'string') {
      const m = rawMode.trim().toLowerCase();
      if (m === 'until_done' || m === 'cues_only') out.continueMode = m;
    }

    const rawPreset = raw.promptPreset !== undefined ? raw.promptPreset : raw.prompt_preset;
    if (typeof rawPreset === 'string' && rawPreset.trim()) {
      out.promptPreset = normalizePromptPreset(rawPreset);
    }

    const rawDelay = raw.minDelaySec !== undefined ? raw.minDelaySec : raw.min_delay_sec;
    if (rawDelay !== undefined && rawDelay !== null && rawDelay !== '') {
      const n = Number(rawDelay);
      if (Number.isFinite(n) && n >= 0) {
        out.minDelaySec = Math.max(0, Math.min(300, Math.round(n)));
      }
    }

    const rawSafe = raw.safeMode !== undefined ? raw.safeMode : raw.safe_mode;
    if (typeof rawSafe === 'boolean') out.safeMode = rawSafe;

    const rawShield = raw.shieldProfile !== undefined ? raw.shieldProfile : raw.shield_profile;
    if (typeof rawShield === 'string' && rawShield.trim()) {
      out.shieldProfile = normalizeShieldProfile(rawShield);
    }

    const rawJitter = raw.jitterMaxSec !== undefined ? raw.jitterMaxSec : raw.jitter_max_sec;
    if (rawJitter !== undefined && rawJitter !== null && rawJitter !== '') {
      const n = Number(rawJitter);
      if (Number.isFinite(n) && n >= 0) {
        out.jitterMaxSec = Math.max(0, Math.min(60, Math.round(n)));
      }
    }

    const rawHourly = raw.hourlyCap !== undefined ? raw.hourlyCap : raw.hourly_cap;
    if (rawHourly !== undefined && rawHourly !== null && rawHourly !== '') {
      const n = Number(rawHourly);
      if (Number.isFinite(n) && n >= 0) {
        out.hourlyCap = Math.max(0, Math.min(500, Math.round(n)));
      }
    }

    if (typeof raw.resetCounters === 'boolean') out.resetCounters = raw.resetCounters;
    return out;
  }

  const TURN_CAP_PRESETS = [
    { value: 8, label: '8 turns' },
    { value: 15, label: '15 turns' },
    { value: 25, label: '25 turns' },
    { value: 50, label: '50 turns' },
    { value: 100, label: '100 turns' },
    { value: 0, label: 'Unlimited (∞)' },
  ];

  function normalizeTurnCap(raw, fallback) {
    if (raw === 0 || raw === '0') return 0;
    const n = Number(raw);
    if (Number.isFinite(n) && n >= 0) return Math.min(5000, Math.round(n));
    return fallback;
  }

  function formatTurnCap(cap) {
    return Number(cap) === 0 ? '∞' : String(cap);
  }

  function computeSafeJitterSec(jitterMaxSec, rng) {
    const max = Math.max(0, Math.min(60, Math.round(Number(jitterMaxSec || 0) || 0)));
    if (max <= 0) return 0;
    const r = typeof rng === 'function' ? Number(rng()) : Math.random();
    const clamped = Number.isFinite(r) ? Math.max(0, Math.min(0.999999, r)) : 0;
    return Math.floor(clamped * (max + 1));
  }

  function pruneHourlyActionLog(timestamps, nowMs) {
    const now = Number.isFinite(Number(nowMs)) ? Number(nowMs) : Date.now();
    const cutoff = now - 3600000;
    if (!Array.isArray(timestamps)) return [];
    return timestamps
      .map(t => Number(t))
      .filter(t => Number.isFinite(t) && t > cutoff && t <= now + 60000)
      .sort((a, b) => a - b);
  }

  function checkHourlyCap(timestamps, hourlyCap, nowMs) {
    const now = Number.isFinite(Number(nowMs)) ? Number(nowMs) : Date.now();
    const cap = Math.max(0, Math.min(500, Math.round(Number(hourlyCap || 0) || 0)));
    const pruned = pruneHourlyActionLog(timestamps, now);
    if (cap <= 0) {
      return { allowed: true, count: pruned.length, cap: 0, waitSeconds: 0, timestamps: pruned };
    }
    if (pruned.length >= cap) {
      const oldest = pruned[0];
      const waitSeconds = Math.max(1, Math.ceil((oldest + 3600000 - now) / 1000));
      return { allowed: false, count: pruned.length, cap, waitSeconds, timestamps: pruned };
    }
    return { allowed: true, count: pruned.length, cap, waitSeconds: 0, timestamps: pruned };
  }

  function resolveSafeModeAction(decision) {
    if (!decision || !decision.action) return null;
    const act = String(decision.action);
    if (act === 'click_allow' || act === 'click_continue' || act === 'click_confirm' || act === 'click_retry') {
      return {
        kind: 'highlight_button',
        buttonKind: act === 'click_allow' ? 'allow' : act === 'click_continue' ? 'continue' : act === 'click_confirm' ? 'confirm' : 'retry',
        action: act,
        reason: `safe_pause_${act}`,
      };
    }
    if (act === 'send_prompt' || act === 'send_retry') {
      return {
        kind: 'prefill_draft',
        buttonKind: 'send',
        action: act,
        reason: `safe_prefill_${act}`,
      };
    }
    if (act === 'attach_and_send') {
      return {
        kind: 'pause_only',
        buttonKind: 'attach',
        action: act,
        reason: 'safe_pause_attach',
      };
    }
    return null;
  }

  function insertDraftIntoComposer(composer, text, opts) {
    if (!composer) return { ok: false, inserted: false, via: '', reason: 'Composer not found' };
    const clean = String(text || '');
    const doc = (opts && opts.doc) || composer.ownerDocument || (typeof document !== 'undefined' ? document : null);
    const win = (opts && opts.win) || (doc && doc.defaultView) || (typeof window !== 'undefined' ? window : null);
    try {
      if (typeof composer.focus === 'function') composer.focus();
    } catch { /* ignore */ }
    if (composer.tagName === 'TEXTAREA' || composer.tagName === 'INPUT') {
      let applied = false;
      try {
        const proto = composer.tagName === 'TEXTAREA'
          ? (win && win.HTMLTextAreaElement && win.HTMLTextAreaElement.prototype) || (typeof HTMLTextAreaElement !== 'undefined' && HTMLTextAreaElement.prototype)
          : (win && win.HTMLInputElement && win.HTMLInputElement.prototype) || (typeof HTMLInputElement !== 'undefined' && HTMLInputElement.prototype);
        const desc = proto ? Object.getOwnPropertyDescriptor(proto, 'value') : null;
        if (desc && typeof desc.set === 'function') {
          desc.set.call(composer, clean);
          applied = true;
        }
      } catch { /* fallback */ }
      if (!applied) composer.value = clean;
      try { composer.dispatchEvent(new Event('input', { bubbles: true })); } catch { /* ignore */ }
      try { composer.dispatchEvent(new Event('change', { bubbles: true })); } catch { /* ignore */ }
      return { ok: true, inserted: true, via: applied ? 'native_value_setter' : 'value_assign' };
    }
    const isLexical = Boolean(
      (composer.hasAttribute && composer.hasAttribute('data-lexical-editor')) ||
      (
        (composer.isContentEditable || (composer.getAttribute && composer.getAttribute('contenteditable') === 'true')) &&
        !(composer.classList && composer.classList.contains('ql-editor')) &&
        !(composer.closest && composer.closest('rich-textarea')) &&
        !(composer.classList && composer.classList.contains('ProseMirror'))
      )
    );
    if (isLexical) {
      try {
        const DT = (win && win.DataTransfer) || (typeof DataTransfer === 'function' ? DataTransfer : null);
        const CE = (win && win.ClipboardEvent) || (typeof ClipboardEvent === 'function' ? ClipboardEvent : null);
        if (DT && CE) {
          const dt = new DT();
          dt.setData('text/plain', clean);
          composer.dispatchEvent(new CE('paste', {
            clipboardData: dt,
            bubbles: true,
            cancelable: true,
          }));
          if (normalizeForCompare(getEditableText(composer)) === normalizeForCompare(clean)) {
            return { ok: true, inserted: true, via: 'lexical_paste' };
          }
        }
      } catch { /* fallback below */ }
    }
    if (doc && typeof doc.execCommand === 'function') {
      try {
        const sel = win && typeof win.getSelection === 'function' ? win.getSelection() : null;
        if (sel && typeof doc.createRange === 'function') {
          const range = doc.createRange();
          range.selectNodeContents(composer);
          sel.removeAllRanges();
          sel.addRange(range);
        }
        const okExec = doc.execCommand('insertText', false, clean);
        if (okExec && normalizeForCompare(getEditableText(composer)) === normalizeForCompare(clean)) {
          return { ok: true, inserted: true, via: 'exec_command_insert' };
        }
      } catch { /* fallback below */ }
    }
    try {
      composer.textContent = clean;
      composer.dispatchEvent(new Event('input', { bubbles: true }));
      return { ok: true, inserted: true, via: 'text_content' };
    } catch (err) {
      return { ok: false, inserted: false, via: '', reason: (err && err.message) || 'Failed to insert draft' };
    }
  }

  const DEFAULT_CONFIG = {
    enabled: false, // Disabled by default per tab — explicit user opt-in
    autoAllow: true, // Auto-accept Allow / Autoriser tool permission prompts while enabled
    safeMode: false, // Semi-automatic Native mode: prefill draft without sending, notify via NOTIFY_AGENT_ASK, highlight native Send button, pause on Allow/Continue/Retry
    jitterMaxSec: 0, // Optional random delay ceiling (0..60s) added before actions
    hourlyCap: 0, // Optional max actions per rolling 60-minute window (0 = unlimited, 0..500)
    autoClickContinue: false, // Standalone opt-in: auto-click "Continue" / "Continuer" cutoff buttons even when Auto-Continue is OFF
    autoAttach: true, // Auto-attach MCP-queued media & [REBOUND_ATTACH: ...] files into the chat
    autoExtract: true, // Auto-extract generated media on [REBOUND_EXTRACT...] directives
    toolBridgeAllowWebWrites: false, // Explicit opt-in: allow Full Auto writes even when Web Search is active
    continueMode: 'until_done', // 'until_done' (default: continue until explicit done or user question) | 'cues_only'
    promptPreset: 'general', // 'general' (neutral default) | 'dev' (tests/verification/commit)
    maxConsecutive: 8,
    maxRetries: 2,
    maxAutoAllows: 120,
    settleMs: 900,
    allowSettleMs: 380,
    cooldownMs: 1600,
    allowCooldownMs: 1100,
    minDelaySec: 0, // Optional user-configured minimum wait (seconds) before every auto-continue
    asyncWaitDefaultSec: 20, // Smart wait (seconds) when the model mentions an in-progress / check-later task
    maxAsyncWaitSec: 300, // Upper bound for smart wait & progressive backoff
    backoffEnabled: true, // Progressive backoff on consecutive pending/in-progress wait turns
    autoWrapUpEnabled: true, // Auto wrap-up at >=90% session quota to prevent model degradation (ON by default)
    autoWrapUpPct: 90,
    autoSendIdleDraft: true, // Auto-send an idle user draft after idleDraftDelaySec of inactivity (ON by default, cancellable)
    idleDraftDelaySec: 10,
    confirmDestructive: true, // Ask inline confirmation before destructive reject/reset/ignore-draft actions (STOP & draft pause stay instant)
    customPrompt: '',
  };

  function fnv1aHex(str) {
    let h = 0x811c9dc5;
    const s = String(str || '');
    for (let i = 0; i < s.length; i++) {
      h ^= s.charCodeAt(i);
      h = Math.imul(h, 0x01000193) >>> 0;
    }
    return h.toString(16).padStart(8, '0');
  }

  function createTurnKeyResolver() {
    const nodeUids = new WeakMap();
    let nextUid = 1;
    return function resolveTurnKey(turnEl, idx, cleanText) {
      const hash = fnv1aHex(cleanText);
      if (turnEl && typeof turnEl === 'object') {
        let uid = nodeUids.get(turnEl);
        if (!uid) {
          uid = nextUid++;
          nodeUids.set(turnEl, uid);
        }
        return `el:${uid}:${hash}`;
      }
      return `${idx}:${hash}`;
    };
  }

  function normalizeForCompare(text) {
    return String(text || '')
      .toLowerCase()
      .replace(/[`*_~#>[\](){}"'\u00ab\u00bb]/g, ' ')
      .replace(/\s+/g, ' ')
      .trim();
  }

  function tokenize(text) {
    const norm = normalizeForCompare(text);
    if (!norm) return new Set();
    return new Set(norm.split(' ').filter(w => w.length > 2));
  }

  function jaccardSimilarity(a, b) {
    const sa = tokenize(a);
    const sb = tokenize(b);
    if (!sa.size && !sb.size) return 1;
    if (!sa.size || !sb.size) return 0;
    let inter = 0;
    for (const w of sa) {
      if (sb.has(w)) inter++;
    }
    const union = sa.size + sb.size - inter;
    return union > 0 ? inter / union : 0;
  }

  function detectStagnation(currentText, previousTexts) {
    const list = Array.isArray(previousTexts) ? previousTexts : [];
    const curNorm = normalizeForCompare(currentText);
    if (!curNorm || !list.length) return { stagnated: false, reason: '' };
    const lastNorm = normalizeForCompare(list[list.length - 1]);
    if (curNorm === lastNorm) {
      return { stagnated: true, reason: 'identical_response' };
    }
    if (curNorm.length >= 40 && lastNorm.length >= 40) {
      const sim = jaccardSimilarity(curNorm, lastNorm);
      if (sim >= 0.90) {
        return { stagnated: true, reason: `repetitive_response (${Math.round(sim * 100)}%)` };
      }
    }
    // Check repeating tail over last 2 turns (A -> B -> A loop)
    if (list.length >= 2) {
      const prev2Norm = normalizeForCompare(list[list.length - 2]);
      if (curNorm === prev2Norm || (curNorm.length >= 40 && jaccardSimilarity(curNorm, prev2Norm) >= 0.90)) {
        return { stagnated: true, reason: 'oscillating_loop' };
      }
    }
    return { stagnated: false, reason: '' };
  }

  function hasUnclosedCodeFence(text) {
    const matches = String(text || '').match(/^\s*```/gm);
    return Boolean(matches && matches.length % 2 === 1);
  }

  function hasOpenChecklistItems(text) {
    return /^\s*(?:[-*]\s+)?\[\s\]\s+\S/m.test(String(text || ''));
  }

  function hasExplicitContinueCue(text) {
    const raw = String(text || '');
    if (!raw.trim()) return false;
    const tail = raw.slice(-2600);
    const ascii = tail.normalize ? tail.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : tail;
    const patterns = [
      /\b(?:limite|plafond|quota)\s+d['’]appels(?:\s+(?:d['’])?outils?)?\b/i,
      /\bpartiel\s*\([^)\n]{0,80}(?:plafond|limite|appels?|outils?|tool|budget|cap)[^)\n]*\)/i,
      /\b(?:tool[\s-]*call|tool)\s+(?:limit|cap|budget)\b/i,
      /\b(?:max(?:imum)?\s+(?:number\s+of\s+)?tool[\s-]*calls?|plafond\s+d['’]outils?\s+atteint)\b/i,
      /\bturn limit\b/i,
      /\benvoie\s*[\u00ab"']?\s*continue\s*[\u00bb"']?/i,
      /\bdis\s*[\u00ab"']?\s*continue\s*[\u00bb"']?/i,
      /\breponds?\s*[\u00ab"']?\s*continue\s*[\u00bb"']?/i,
      /\b(?:send|reply|say|type)\s*[\u00ab"']?\s*continue\s*[\u00bb"']?/i,
      /\b(?:reponds?|dis|envoie)\s+(?:simplement\s+)?[\u00ab"']?\s*(?:vas-y|go)\s*[\u00bb"']?/i,
      /\bto continue\b[\s\S]{0,60}$/i,
      /\bpour continuer\b[\s\S]{0,60}$/i,
      /\bsuite immediate\b/i,
      /\bprochaines? etapes?\b[\s\S]{0,400}\bcontinue/i,
      /\bremaining steps?\b[\s\S]{0,400}\bcontinue/i,
      /\b(?:restant|reste)\s+a\s+(?:executer|faire|traiter|terminer|completer|lancer|uploader|verifier|corriger|mettre\s+a\s+jour|finaliser|publier|commiter|pousser|reconstruire|compiler|tester|valider|deployer)\b/i,
      /\b(?:prochaine\s+(?:relance|passe|etape|reponse)|au\s+prochain\s+[\u00ab"'`]?(?:tour|continue|go|message|prompt|envoi)|prochain\s+[\u00ab"'`]?(?:tour|continue|go|message|prompt))\b/i,
      /\b(?:remaining|left)\s+to\s+(?:run|execute|do|complete|finish|upload|process|check|update|finalize|publish|commit|push|rebuild|build|test|verify|deploy)\b/i,
      /\bnext\s+[\u00ab"'`]?(?:continue|prompt|message|turn|pass|run)\b/i,
      /\b(?<!(?:aucun|aucune|pas de|sans|0)\s)(?:[1-9]\d*\s+(?:[\w-]+\s+){0,2}restant(?:e?s)?|(?:etapes?|taches?|fichiers?|actions?|clips?|tests?|elements?|points?|parties?|blocs?)\s+restant(?:e?s)?)\b/i,
      /\b(?<!(?:aucun|aucune|no|nothing|0)\s)(?:[1-9]\d*\s+(?:[\w-]+\s+){0,2}remaining|remaining\s+(?:steps?|tasks?|files?|items?|clips?|tests?|work))\b/i,
      /\bil\s+(?:nous\s+)?reste\s+(?!(?:rien|plus\s+rien|aucun|aucune|0)\b)\S/i,
      /\b(?:encore\s+a\s+(?:faire|executer|traiter|terminer|lancer|uploader|verifier|corriger|completer|mettre\s+a\s+jour|finaliser|publier|commiter|pousser|reconstruire|compiler|tester|valider|deployer)|still\s+(?:left|remaining|need(?:s)?\s+to|to\s+(?:do|run|finish|complete|upload|update|finalize|publish|commit|push|rebuild|build|test|verify|deploy)))\b/i,
      /\b(?:prochaines?\s+etapes?|suite\s+a\s+faire|a\s+faire\s+ensuite|next\s+steps?)\s*:/i,
      /\bshall i continue\b/i,
      /\bveux-tu que je continue\b/i,
      /\bwould you like me to continue\b/i,
      /\bcontinue\s+from\s+here\b/i,
      /\b(?:tu\s+veux|veux-tu|souhaites-tu|est-ce\s+que\s+tu\s+veux)\s+que\s+j(?:e\s+(?:continue|poursuive|lance|fasse|corrige|modifie|passe|commence|cree|publie|commit|verifie|teste)|['’](?:applique|execute|enchaine|implemente|envoie))\b/i,
      /\b(?:want\s+me\s+to|would\s+you\s+like\s+me\s+to|shall\s+i|should\s+i)\s+(?:continue|proceed|go\s+ahead|apply|run|fix|implement|execute|start|commit|publish|test|verify)\b/i,
      /\b(?:on\s+(?:continue|enchaine|passe\s+a\s+la\s+suite)|je\s+(?:continue|lance|poursuis|passe\s+a\s+la\s+suite)|pret\s+pour\s+la\s+suite)\s*\?/i,
      /\b(?:shall\s+we\s+continue|ready\s+to\s+(?:continue|proceed)|ready\s+for\s+the\s+next\s+step|should\s+we\s+proceed)\s*\?/i,
      /\b(?:tu\s+veux|veux-tu|souhaites-tu)\s+que\s+je\s+m['’]en\s+occupe\b/i,
      /\bdis-moi\s+si\s+tu\s+veux\s+que\s+j(?:e\s+(?:continue|lance|fasse|corrige|passe|publie)|['’](?:applique|enchaine|implemente))\b/i,
      /\blet\s+me\s+know\s+if\s+you\s+(?:want|would\s+like)\s+me\s+to\s+(?:continue|proceed|apply|run|fix|implement|go\s+ahead)\b/i,
    ];
    if (hasLiveProtocolTag(raw, /\[REBOUND_CONTINUE\]/i)) return true;
    return patterns.some(re => re.test(ascii));
  }

  function getChatConversationKey(rawUrl) {
    try {
      const u = new URL(String(rawUrl || ''));
      let path = u.pathname.replace(/\/+$/, '') || '/';
      if (/^\/u\/0(\/|$)/i.test(path)) {
        path = path.replace(/^\/u\/0(?=\/|$)/i, '') || '/';
      }
      return `${u.origin.toLowerCase()}${path}`;
    } catch {
      return String(rawUrl || '').trim();
    }
  }

  function isNewChatUrlTransition(prevUrl, nextUrl) {
    try {
      const u1 = new URL(String(prevUrl || ''));
      const u2 = new URL(String(nextUrl || ''));
      if (u1.origin.toLowerCase() !== u2.origin.toLowerCase()) return false;
      const p1 = u1.pathname.replace(/\/+$/, '').replace(/^\/u\/0(?=\/|$)/i, '');
      const p2 = u2.pathname.replace(/\/+$/, '').replace(/^\/u\/0(?=\/|$)/i, '');
      if (/^\/(?:u\/\d+\/)?app$/i.test(p1) && /^\/(?:u\/\d+\/)?app\/[^/]+$/i.test(p2)) {
        return true;
      }
      if ((!p1 || p1 === '/') && /^\/(?:u\/\d+\/)?app(?:\/[^/]+)?$/i.test(p2)) {
        return true;
      }
      if (/^\/u\/\d+$/i.test(p1) && p2.toLowerCase().startsWith(`${p1.toLowerCase()}/app`)) {
        return true;
      }
      const gemNew = p1.match(/^(\/(?:u\/\d+\/)?gem\/[^/]+)$/i);
      if (gemNew && p2.toLowerCase().startsWith(`${gemNew[1].toLowerCase()}/`)) {
        const rest = p2.slice(gemNew[1].length + 1);
        return Boolean(rest && !rest.includes('/'));
      }
      if (/^\/(?:new|projects?\/[^/]+)$/i.test(p1) && /^\/(?:chat|c|s)\/[^/]+$/i.test(p2)) {
        return true;
      }
      if (/^\/a\/chat(?:\/s\/new)?$/i.test(p1) && /^\/a\/chat\/s\/[^/]+$/i.test(p2)) {
        return true;
      }
      if ((!p1 || p1 === '/') && /^\/(?:c|chat|s|a\/chat\/s)\/[^/]+$/i.test(p2)) {
        return true;
      }
      return false;
    } catch {
      return false;
    }
  }

  /** True while the address names no conversation yet (home page, new chat, project or gem page). */
  function isBlankChatUrl(rawUrl) {
    try {
      const p = new URL(String(rawUrl || '')).pathname.replace(/\/+$/, '').replace(/^\/u\/\d+(?=\/|$)/i, '');
      return !p || /^\/(?:app|new|gem\/[^/]+|projects?\/[^/]+|c\/new-chat|a\/chat(?:\/s\/new)?)$/i.test(p);
    } catch {
      return true;
    }
  }

  function isNonGenerationStopLabel(rawText) {
    const raw = String(rawText || '').replace(/\s+/g, ' ').trim();
    if (!raw) return false;
    const ascii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
    return /\b(feedback|commentaire|signaler|stop\s*sequence|sequence.*arret|listen(?:ing)?|dictat(?:e|ion|ing)|dictee|record(?:ing)?|enregistrement|audio|voice|voix|speech|micro(?:phone)?|read(?:\s*aloud)?|reading|lecture|playback|video|screen\s*shar(?:e|ing)|partage\s*d['’]ecran)\b/i.test(ascii);
  }

  function isSameConversationUrl(prevUrl, nextUrl) {
    const k1 = getChatConversationKey(prevUrl);
    const k2 = getChatConversationKey(nextUrl);
    if (!k1 || !k2) return true;
    return k1 === k2 || isNewChatUrlTransition(prevUrl, nextUrl);
  }

  function isConfirmButtonLabel(rawText, allowBareYes) {
    const raw = String(rawText || '').replace(/\s+/g, ' ').trim();
    if (!raw || raw.length > 48) return false;
    const ascii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
    if (/^(yes,?\s*please|yes,?\s*go\s*ahead|yes,?\s*do\s*it|go\s*ahead|proceed|oui,?\s*s['’]il\s*(?:vous|te)\s*plait|oui,?\s*(?:merci|vas-y|volontiers|continue|applique|lance|fais-le))$/i.test(ascii)) {
      return true;
    }
    if (allowBareYes && /^(yes|oui)$/i.test(ascii)) {
      return true;
    }
    return false;
  }

  /**
   * Returns a preference score (0 = not an allow button, 1..6 = higher preferred)
   * for tool / MCP permission buttons. By default prefers the narrowest scope
   * ("Allow once" / "Autoriser une fois") over session-scoped and durable
   * ("Always allow") options. When Full Trust (`opts.trustMode === 'full'` or
   * `opts.preferAlwaysAllow === true`) is active, prefers durable "Always allow" /
   * "Toujours autoriser" (score 6) over single-use allow (score 5).
   */
  function isAllowButtonLabel(rawText, hasContextOrNegativeSibling, opts) {
    const raw = String(rawText || '').replace(/\s+/g, ' ').trim();
    if (!raw || raw.length > 64) return 0;
    const ascii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
    // Explicitly reject negative / refusal labels
    if (/^(?:don['’]?t|do\s+not|never|ne\s+pas|ne\s+jamais|disallow|deny|decline|reject|cancel|refuser|rejeter|annuler|ignorer|bloquer)\b/i.test(ascii)) {
      return 0;
    }
    const preferAlways = Boolean(
      opts && (opts.preferAlwaysAllow === true || String(opts.trustMode || '').trim().toLowerCase() === 'full')
    );
    // Durable allow ("Always allow" / "Toujours autoriser") — priority 6 in Full Trust mode, priority 2 otherwise (context required)
    if (
      hasContextOrNegativeSibling &&
      /^(?:always\s+allow|allow\s+always|toujours\s+autoriser|autoriser\s+toujours|always\s+approve|toujours\s+approuver)(?:\s+(?:for\s+this\s+\w+|this\s+\w+|pour\s+cet\s+\w+|pour\s+cette\s+\w+|cet\s+\w+|cette\s+\w+))?$/i.test(ascii)
    ) {
      return preferAlways ? 6 : 2;
    }
    // Priority 5: single-use allow ("Allow once" / "Autoriser une fois") — narrowest scope preferred by default
    if (/^(?:allow|autoriser|approve|approuver)\s+(?:once|this\s+time|for\s+now|une\s+fois|cette\s+fois(?:-ci)?|pour\s+l['’]instant)$/i.test(ascii)) {
      return 5;
    }
    // Priority 4: chat/session-scoped allow
    if (/^(?:allow|autoriser)\s+(?:for\s+this\s+(?:chat|conversation|session|thread)|in\s+this\s+(?:chat|conversation)|this\s+(?:chat|conversation|session)|pour\s+(?:cette\s+(?:discussion|conversation|session)|ce\s+chat)|cette\s+discussion)$/i.test(ascii)) {
      return 4;
    }
    // Priority 3: bare permission verbs ("Allow" / "Autoriser" / "Approve") — require tool/refusal context
    if (
      hasContextOrNegativeSibling &&
      /^(?:allow|autoriser|approve|approuver|authorize|authorise|permit|grant(?:\s+access)?|accorder(?:\s+l['’]?acces)?)$/i.test(ascii)
    ) {
      return 3;
    }
    // Priority 1: generic confirmation/execution labels — ONLY when paired with a refusal sibling or tool context
    if (
      hasContextOrNegativeSibling &&
      /^(?:accept|accepter|accept\s+once|accepter\s+une\s+fois|confirm|confirmer|confirm\s+(?:action|and\s+run)|confirmer\s+l['’]?action|run(?:\s+tool)?|execute|executer(?:\s+l['’]?outil)?)$/i.test(ascii)
    ) {
      return 1;
    }
    return 0;
  }

  function isNonToolPermissionContext(text) {
    const raw = String(text || '').trim();
    if (!raw) return false;
    const ascii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
    return (
      /\b(cookies?|privacy\s+policy|politique\s+de\s+confidentialite|terms\s+of\s+service|conditions\s+d['’]utilisation|gdpr|rgpd|consentement\s+aux\s+cookies)\b/i.test(ascii) ||
      /\b(microphone|camera|webcam|notifications?|geolocation|localisation)\b/i.test(ascii) ||
      /\b(oauth|google\s+(?:account|workspace|drive|calendar|docs|photos|maps)|compte\s+google|gmail|web\s*&?\s*app\s+activity|activite\s+sur\s+le\s+web|gemini\s+apps?\s+activity|activite\s+dans\s+les\s+applications\s+gemini|share\s+your\s+data|partager\s+vos\s+donnees|third[\s-]party\s+(?:access|apps?)|acces\s+a\s+votre\s+compte|access\s+your\s+google)\b/i.test(ascii) ||
      /\b(delete\s+(?:this\s+|the\s+)?(?:chat|conversation|account|history|gem)|supprimer\s+(?:cette\s+|ce\s+|le\s+|la\s+)?(?:discussion|conversation|compte|historique)|sign\s+out|log\s+out|se\s+deconnecter|deconnexion|clear\s+(?:all\s+)?history|effacer\s+l['’]?historique|permanently\s+delete|supprimer\s+definitivement)\b/i.test(ascii)
    );
  }

  // Generic labels ("Confirm", "Accept", "Run") also close payment, deletion or "leave the page" dialogs:
  // a Cancel button beside them proves nothing, the request itself must name a tool.
  function isToolRequestText(text) {
    const raw = String(text || '');
    const ascii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
    return /\b(mcp|rebound|tools?|outils?|connectors?|connecteurs?|commands?|commandes?)\b/i.test(ascii);
  }

  function scoreAllowButton(btn, ctxText, opts) {
    const hasCtx = isToolPermissionContextText(ctxText) || hasRefusalSiblingButton(btn);
    const score = isAllowButtonLabel(cleanButtonLabel(btn), hasCtx, opts);
    return score === 1 && !isToolRequestText(ctxText) ? 0 : score;
  }

  function isToolPermissionContextText(text) {
    const raw = String(text || '').trim();
    if (!raw) return false;
    const ascii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
    return /\b(mcp|rebound|tool|outil|connector|connecteur|extension|app|server|serveur|permission|autoris\w*|allow|approve|approuver|execute|executer|run\s+this|access\s+to|acces\s+a|file|fichier|command|commande|workspace|folder|dossier)\b/i.test(ascii);
  }

  function stripQuotedProtocolTags(text) {
    return String(text || '')
      .replace(/```[\s\S]*?```/g, ' ')
      .replace(/`[^`\n]*`/g, ' ')
      .replace(/[\u00ab"']\s*\[REBOUND_(?:DONE|ASK|CONTINUE|WAIT(?::[^\]]*)?|ATTACH(?::[^\]]*)?|EXTRACT(?::[^\]]*)?)\]\s*[\u00bb"']/gi, ' ');
  }

  function wrapDomCodeProtocolTags(rootEl) {
    if (!rootEl || typeof rootEl.querySelectorAll !== 'function') return;
    const tagRe = /\[REBOUND_(?:DONE|ASK|CONTINUE|WAIT(?::[^\]]*)?|ATTACH(?::[^\]]*)?|EXTRACT(?::[^\]]*)?)\]/i;
    for (const pre of [...rootEl.querySelectorAll('pre')]) {
      const txt = String(pre.textContent || '');
      if (!tagRe.test(txt)) continue;
      const wrapped = `\n\`\`\`\n${txt}\n\`\`\`\n`;
      if (typeof pre.replaceWith === 'function') {
        pre.replaceWith(wrapped);
      } else {
        pre.textContent = wrapped;
      }
    }
    for (const code of [...rootEl.querySelectorAll('code')]) {
      const txt = String(code.textContent || '');
      if (!tagRe.test(txt)) continue;
      const wrapped = `\`${txt.replace(/`/g, '')}\``;
      if (typeof code.replaceWith === 'function') {
        code.replaceWith(wrapped);
      } else {
        code.textContent = wrapped;
      }
    }
  }

  function restoreDomReboundCallTags(rootEl) {
    if (!rootEl || typeof rootEl.querySelectorAll !== 'function') return;
    for (const el of [...rootEl.querySelectorAll('rebound_call')]) {
      const inner = String(el.textContent || '');
      const wrapped = `\n<rebound_call>\n${inner}\n</rebound_call>\n`;
      if (typeof el.replaceWith === 'function') {
        el.replaceWith(wrapped);
      } else {
        el.textContent = wrapped;
      }
    }
  }

  // Attach / extract tags are orders only when they close the answer, like every other protocol tag:
  // an explanation that mentions them must never upload or save anything.
  function parseAttachDirectives(text) {
    const paths = [];
    const seen = new Set();
    let includeLatestStudioMedia = false;
    for (const m of findLiveProtocolTagMatches(text, /\[REBOUND_ATTACH\s*:\s*([^\]]+)\]/i)) {
      const inner = String(m[1] || '');
      const parts = inner.split(/[,;|\n]+/);
      for (const part of parts) {
        const cleaned = part.trim().replace(/^["'`\u00ab]+|["'`\u00bb]+$/g, '').trim();
        if (!cleaned) continue;
        const low = cleaned.toLowerCase();
        if (low === '@latest-capture' || low === '@latest' || low === 'latest-capture' || low === 'studio-media') {
          includeLatestStudioMedia = true;
          continue;
        }
        const norm = cleaned.replace(/\\/g, '/').replace(/^\/+/, '');
        if (!norm || seen.has(norm.toLowerCase())) continue;
        seen.add(norm.toLowerCase());
        paths.push(norm);
        if (paths.length >= 6) break;
      }
      if (paths.length >= 6) break;
    }
    if (!paths.length && !includeLatestStudioMedia) return null;
    return { paths, includeLatestStudioMedia };
  }

  function parseExtractDirectives(text) {
    const m = findLiveProtocolTagMatches(text, /\[REBOUND_EXTRACT(?:\s*:\s*([^\]]*))?\]/i)[0];
    if (!m) return null;
    const rawTarget = String(m[1] || '').trim().replace(/^["'`\u00ab]+|["'`\u00bb]+$/g, '').trim();
    if (!rawTarget) {
      return { outputDir: 'gemini-media', filenamePrefix: 'gemini-asset' };
    }
    const norm = rawTarget.replace(/\\/g, '/').replace(/^\/+|\/+$/g, '');
    if (!norm) {
      return { outputDir: 'gemini-media', filenamePrefix: 'gemini-asset' };
    }
    const segs = norm.split('/').filter(Boolean);
    const last = segs[segs.length - 1] || '';
    if (/\.(?:png|jpe?g|webp|gif|svg|wav|mp3|ogg|mp4|webm)$/i.test(last)) {
      const stem = last.replace(/\.[^.]+$/, '') || 'gemini-asset';
      const dir = segs.length > 1 ? segs.slice(0, -1).join('/') : 'gemini-media';
      return { outputDir: dir, filenamePrefix: stem };
    }
    return { outputDir: norm, filenamePrefix: 'gemini-asset' };
  }

  function collectPendingAttachments(groundTruth, consumedIds) {
    const empty = { projectPaths: [], capturePaths: [], ids: [], labels: [] };
    if (!groundTruth || groundTruth.scopeMatched === false) return empty;
    const list = Array.isArray(groundTruth.pendingAttachments) ? groundTruth.pendingAttachments : [];
    if (!list.length) return empty;
    const consumed = consumedIds instanceof Set
      ? consumedIds
      : new Set(Array.isArray(consumedIds) ? consumedIds : []);
    const projectPaths = [];
    const capturePaths = [];
    const ids = [];
    const labels = [];
    const seenKeys = new Set();
    for (const item of list) {
      if (!item || typeof item !== 'object') continue;
      const id = Number(item.id || 0);
      if (id > 0 && consumed.has(id)) continue;
      const kind = item.kind === 'capture' ? 'capture' : 'project';
      const p = String(item.path || '').trim();
      if (!p) continue;
      const key = `${kind}:${p.toLowerCase()}`;
      if (seenKeys.has(key)) continue;
      seenKeys.add(key);
      if (kind === 'capture') {
        capturePaths.push(p);
      } else {
        projectPaths.push(p);
      }
      if (id > 0) ids.push(id);
      labels.push(p);
      if (projectPaths.length + capturePaths.length >= 6) break;
    }
    return { projectPaths, capturePaths, ids, labels };
  }

  function isPermanentMissingAttachmentError(errMsg) {
    const s = String(errMsg || '').toLowerCase();
    if (!s) return false;
    return /\b(file not found|capture not found|no such file|enoent|outside project folder|not a file)\b/.test(s);
  }

  function buildAttachmentFollowUpPrompt(labels, opts) {
    const list = Array.isArray(labels) ? labels.filter(Boolean) : [];
    const isFrench = Boolean(opts && opts.isFrench);
    const joined = list.length ? list.join(', ') : (isFrench ? 'le(s) fichier(s)' : 'the requested file(s)');
    return isFrench
      ? `Rebound Auto a joint directement dans cette conversation : ${joined}. Inspecte visuellement la pi\u00e8ce jointe et poursuis la t\u00e2che en cours. Termine par [REBOUND_DONE] d\u00e8s que tout est fini (ou [REBOUND_ASK] si tu attends un choix humain).`
      : `Rebound Auto attached directly to this chat: ${joined}. Visually inspect the attachment(s) and continue the current task. End with [REBOUND_DONE] when finished (or [REBOUND_ASK] if waiting for human input).`;
  }

  function buildExtractionFollowUpPrompt(savedFiles, opts) {
    const list = Array.isArray(savedFiles) ? savedFiles.filter(Boolean) : [];
    const isFrench = Boolean(opts && opts.isFrench);
    const joined = list.length ? list.join(', ') : (isFrench ? 'les m\u00e9dias g\u00e9n\u00e9r\u00e9s' : 'the generated media');
    return isFrench
      ? `Rebound Auto a extrait et enregistr\u00e9 les m\u00e9dias g\u00e9n\u00e9r\u00e9s dans le projet : ${joined}. Poursuis les \u00e9tapes restantes ou termine par [REBOUND_DONE].`
      : `Rebound Auto extracted and saved the generated media into the project: ${joined}. Continue remaining steps or end with [REBOUND_DONE].`;
  }

  const PROTOCOL_TAG_ANY_RE = /\[REBOUND_(?:DONE|ASK|CONTINUE|(?:WAIT|ATTACH|EXTRACT)(?:\s*:[^\]]*)?)\]/gi;

  function findLiveProtocolTagMatches(text, tagRe) {
    const raw = String(text || '');
    if (!raw.trim()) return [];
    const unquotedTail = stripQuotedProtocolTags(raw).slice(-1400);
    const re = new RegExp(tagRe.source, 'gi');
    const metaBeforeRe = /(?:^|[\n.!?;:])[^\n.!?;:]{0,64}\b(?:sans|pas|non|without|not|no|par|with|avec|ou|or|comme|like|sur|pour|about|regarding|concerning|contre|entre|dans|de|du|des|emit(?:s|ting)?|emets?|emette|envoie|send(?:s|ing)?|balise|tag|marqueur|marker|mot-cle|keyword|literal|exemple|example|ecris|write|retourne|return(?:s|ing)?|ajoute|add(?:s|ing)?|contient|contains|mentionne|mentions|parse(?:r|s|ing)?|detecte|detects|declenche|triggers|ignore|ignores|faux|fausse|false|termine\s+par|end\s+with)\s*[:(]?\s*$/i;
    const found = [];
    let m;
    while ((m = re.exec(unquotedTail)) !== null) {
      const beforeRaw = unquotedTail.slice(Math.max(0, m.index - 80), m.index);
      const beforeAscii = beforeRaw.normalize ? beforeRaw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : beforeRaw;
      const lastLineBefore = beforeAscii.split('\n').pop() || '';
      // Reject tags mentioned inside Markdown tables (e.g. "| [REBOUND_ASK] | description |")
      if (lastLineBefore.includes('|')) continue;
      // Reject tags inside parenthetical explanations (e.g. "(ou [REBOUND_ASK] si besoin)")
      const openParens = (lastLineBefore.match(/\(/g) || []).length;
      const closeParens = (lastLineBefore.match(/\)/g) || []).length;
      if (openParens > closeParens) continue;
      // Reject prose meta-mentions ("sans [REBOUND_DONE]", "termine par [REBOUND_ASK]", "bug sur [REBOUND_WAIT:30s]")
      if (metaBeforeRe.test(lastLineBefore)) continue;
      // Strict terminal directive check: after the tag, ONLY whitespace, other adjacent [REBOUND_*]
      // protocol directives, and trivial trailing punctuation/markdown formatting (., *, _) are allowed.
      const afterRaw = unquotedTail.slice(m.index + m[0].length);
      const afterWithoutPeers = afterRaw.replace(PROTOCOL_TAG_ANY_RE, ' ');
      const afterCleaned = afterWithoutPeers.replace(/[\s.*_]+/g, '').trim();
      if (afterCleaned.length > 0) continue;
      found.push(m);
    }
    return found;
  }

  function findLiveProtocolTagMatch(text, tagRe) {
    return findLiveProtocolTagMatches(text, tagRe).pop() || null;
  }

  function parseWaitDirective(text) {
    const m = findLiveProtocolTagMatch(
      text,
      /\[REBOUND_WAIT\s*:\s*(\d+)\s*(s|sec|secs|secondes?|m|min|mins|minutes?)?\]/i
    );
    if (!m) return null;
    const n = parseInt(m[1], 10);
    if (!Number.isFinite(n) || n <= 0) return null;
    const unit = String(m[2] || 's').toLowerCase();
    const rawSec = unit.startsWith('m') ? n * 60 : n;
    const clamped = Math.max(3, Math.min(600, rawSec));
    return {
      waitSeconds: clamped,
      source: 'protocol_tag',
      reason: `protocol_wait (${clamped}s)`,
    };
  }

  function detectAsyncProcessWaitCue(text, opts) {
    const raw = String(text || '');
    if (!raw.trim()) return null;
    const cfg = opts || {};
    const defaultSec = Math.max(5, Math.min(300, Number(cfg.defaultSec || DEFAULT_CONFIG.asyncWaitDefaultSec) || 20));
    const maxSec = Math.max(defaultSec, Math.min(600, Number(cfg.maxSec || DEFAULT_CONFIG.maxAsyncWaitSec) || 300));
    const streak = Math.max(0, Number(cfg.streak || 0) || 0);
    const backoffEnabled = cfg.backoffEnabled !== false;

    const explicitTag = parseWaitDirective(raw);
    if (explicitTag) return explicitTag;

    const tail = raw.slice(-2200);
    const ascii = tail.normalize ? tail.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : tail;

    // 1. Explicit duration mentioned with wait / check-back / retry wording
    const explicitDurPatterns = [
      /\b(?:attend(?:s|re|ez)?|patiente(?:z)?|reviens|revenir|revien(?:s|dra)|verifi(?:e|er|era|ez)|re-?verifi(?:e|er|ez)|relanc(?:e|er|ez)|reessaye(?:r|z)?)\s+(?:un\s+peu\s+)?(?:dans|d['’]ici|apres|environ|pendant|encore|~)?\s*(\d{1,3})\s*(s|sec|secs|secondes?|m|min|mins|minutes?)\b/i,
      /\b(?:wait|check(?:\s+back)?|try\s+again|poll\s+again|verify|recheck|re-?check|retry|continue|come\s+back)\s+(?:in|after|for|about|roughly|~)?\s*(\d{1,3})\s*(s|sec|secs|seconds?|m|min|mins|minutes?)\b/i,
    ];
    for (const re of explicitDurPatterns) {
      const m = ascii.match(re);
      if (m) {
        const n = parseInt(m[1], 10);
        if (Number.isFinite(n) && n > 0) {
          const unit = String(m[2] || 's').toLowerCase();
          const sec = Math.max(5, Math.min(maxSec, unit.startsWith('m') ? n * 60 : n));
          return {
            waitSeconds: sec,
            source: 'explicit_duration',
            reason: `async_wait_hint (${sec}s)`,
          };
        }
      }
    }

    // 2. Async/in-progress task phrases ("check later", "still running", FR/EN equivalents)
    const asyncCuePatterns = [
      /\b(?:verifi(?:er|e|ez|era)|re-?verifi(?:er|e)|controler|regarder|revenir|tester|relancer)\s+(?:un\s+peu\s+)?plus\s+tard\b/i,
      /\b(?:il\s+(?:va\s+)?falloir|faudra|on\s+pourra|je\s+(?:vais|pourrai))\s+(?:[\w'’]+\s+){0,3}(?:plus\s+tard|apres\s+la\s+fin|une\s+fois\s+(?:termine|fini|pret))\b/i,
      /\b(?:generation|compilation|build|rendu|upload|telechargement|traitement|processus|job|tache|script|analyse|recherche|deep\s+research|export)\s+(?:est\s+)?(?:toujours\s+|encore\s+)?(?:en\s+cours|lancee?|demarree?|non\s+terminee?|pas\s+encore\s+(?:terminee?|finie?|prete?))\b/i,
      /\b(?:pas\s+encore\s+(?:terminee?|finie?|prete?)|toujours\s+en\s+(?:cours|train\s+de\s+(?:tourner|generer|compiler|charger|traiter|calculer|executer))|tourne\s+(?:encore|toujours|en\s+arriere[- ]plan)|en\s+arriere[- ]plan)\b/i,
      /\b(?:patiente(?:z)?|attends?\s+un\s+(?:peu|moment|instant))\b/i,
      /\b(?:check(?:\s+back)?|verify|recheck|come\s+back|poll)\s+(?:a\s+bit\s+)?later\b/i,
      /\b(?:generation|build|compilation|render(?:ing)?|upload|download|processing|process|job|task|script|analysis|deep\s+research|export)\s+(?:is\s+)?(?:still\s+)?(?:in\s+progress|running|underway|started|queued|pending|not\s+(?:yet\s+)?(?:finished|complete|done|ready))\b/i,
      /\b(?:still\s+(?:running|generating|building|compiling|rendering|processing|loading|in\s+progress)|not\s+(?:yet\s+)?(?:finished|done|ready)|running\s+in\s+(?:the\s+)?background)\b/i,
    ];
    if (!asyncCuePatterns.some(re => re.test(ascii))) {
      return null;
    }

    const etaMatch = ascii.match(/\b(?:prend(?:ra)?|va\s+prendre|takes?|will\s+take|eta|environ|about|roughly)\s*(?:~|environ|about)?\s*(\d{1,3})\s*(s|sec|secs|secondes?|seconds?|m|min|mins|minutes?)\b/i);
    let baseSec = defaultSec;
    if (etaMatch) {
      const n = parseInt(etaMatch[1], 10);
      if (Number.isFinite(n) && n > 0) {
        const unit = String(etaMatch[2] || 's').toLowerCase();
        const fullSec = unit.startsWith('m') ? n * 60 : n;
        baseSec = Math.max(defaultSec, Math.min(maxSec, Math.round(fullSec * 0.6)));
      }
    }

    const mults = [1, 1.5, 2.25, 3, 4];
    const mult = backoffEnabled ? mults[Math.min(streak, mults.length - 1)] : 1;
    const waitSeconds = Math.max(5, Math.min(maxSec, Math.round(baseSec * mult)));
    return {
      waitSeconds,
      source: streak > 0 && backoffEnabled ? 'async_backoff' : 'async_cue',
      reason: streak > 0 && backoffEnabled
        ? `async_in_progress_backoff (${waitSeconds}s, #${streak + 1})`
        : `async_in_progress (${waitSeconds}s)`,
    };
  }

  function hasLiveProtocolTag(text, tagRe) {
    return Boolean(findLiveProtocolTagMatch(text, tagRe));
  }

  function hasExplicitDoneTag(text) {
    return hasLiveProtocolTag(text, /\[REBOUND_DONE\]/i);
  }

  function hasExplicitAskTag(text) {
    return hasLiveProtocolTag(text, /\[REBOUND_ASK\]/i);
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

  function hasExplicitCompletionCue(text) {
    const raw = String(text || '');
    if (!raw.trim()) return false;
    if (hasExplicitDoneTag(raw)) return true;
    // Never mistake a partial tool-call cap report ("PARTIEL (plafond d'appels outils atteint)") for completion.
    const rawAscii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
    if (/\b(?:partiel\s*\([^)\n]{0,80}(?:plafond|limite|appels?|outils?|tool|cap)|(?:plafond|limite)\s+d['’]appels(?:\s+(?:d['’])?outils?)?\s+atteint|tool[\s-]*call\s+(?:limit|cap)\s+reached)\b/i.test(rawAscii)) {
      return false;
    }
    const stripped = stripQuotedProtocolTags(raw)
      .replace(/[\u00ab"'][^\u00bb"'\n]{1,120}[\u00bb"']/g, ' ');
    const tail = stripped.slice(-900);
    const ascii = tail.normalize ? tail.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : tail;
    const patterns = [
      /\b(?:tache|travail|migration|release|deploiement)\s+(?:est\s+)?(?:entierement\s+|completement\s+)?termine[es]?\b/i,
      /\btout est (?:termine|fini|pret|verifie|pousse|publie)\b/i,
      /\bc['’]est\s+(?:maintenant\s+)?(?:entierement\s+|completement\s+)?(?:termine|fini)\b(?!\s+pour\b)/i,
      /\b(?:rien|plus\s+rien)\s+(?:d['’]autre\s+)?a\s+faire\b/i,
      /\b(?:0|aucun(?:e)?)\s+(?:etape|tache|action|clip|fichier|element)s?\s+restant(?:e?s)?\b/i,
      /\b(?:all done|fully complete|task complete|everything is (?:now )?(?:complete|done|finished)|work is (?:now )?(?:complete|done|finished)|all steps (?:are )?complete|nothing left to do|no (?:remaining|further) (?:steps?|tasks?|actions?|work))\b/i,
      /\baucune action restante\b/i,
    ];
    const negOrCondPrefixRe = /(?:^|[\n.!;:])[^\n.!;:]{0,60}\b(?:n['’]est\s+pas|ne\s+sont\s+pas|pas\s+encore|non|jamais|not\s+(?:yet\s+)?|isn['’]t|aren['’]t|wasn['’]t|until|before|once|when|if|si|quand|lorsque|des\s+que|tant\s+que|avant\s+que|verifier\s+(?:si|que)|check\s+(?:if|whether))\s*$/i;
    for (const re of patterns) {
      const m = re.exec(ascii);
      if (!m) continue;
      const before = ascii.slice(Math.max(0, m.index - 80), m.index);
      const after = ascii.slice(m.index + m[0].length, m.index + m[0].length + 6);
      if (negOrCondPrefixRe.test(before)) continue;
      if (/^\s*\?/.test(after)) continue;
      return true;
    }
    return false;
  }

  function hasBlockingUserQuestion(text) {
    const raw = String(text || '');
    if (!raw.trim()) return false;
    if (hasExplicitAskTag(raw)) return true;
    if (hasExplicitContinueCue(raw)) return false;
    const stripped = stripQuotedProtocolTags(raw);
    const tail = stripped.slice(-900);
    // Ignore Markdown table rows so technical comparison matrices never trigger false Ask.
    const nonTableTail = tail
      .split('\n')
      .filter(line => !/^\s*\|.*\|\s*$/.test(line))
      .join('\n');
    const ascii = nonTableTail.normalize ? nonTableTail.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : nonTableTail;
    const hasQuestionMark = /\?/.test(ascii);
    // Open choice / preference questions where the user must pick a direction
    if (hasQuestionMark) {
      const choicePatterns = [
        /\b(?:sur\s+lequel|laquelle|lequel|lesquels|lesquelles|quelle\s+option|quel\s+choix|quelle\s+approche|quelle\s+direction|quel\s+mode|que\s+preferes-tu|tu\s+preferes|preferes-tu|veux-tu\s+choisir|choisis\s+entre)\b/i,
        /\b(?:which\s+(?:option|one|approach|direction|mode|way)|do\s+you\s+prefer|would\s+you\s+prefer|choose\s+between|what\s+would\s+you\s+like\s+me\s+to|what\s+should\s+i\s+(?:do|use|pick|choose))\b/i,
        /\boption\s+(?:a|1)\b[\s\S]{0,160}\boption\s+(?:b|2)\b/i,
      ];
      if (choicePatterns.some(re => re.test(ascii))) return true;
    }
    // Owner-only / credentials / explicit confirmation before risky action.
    // Bare mentions of "api key" or "mot de passe" in code/reports never trigger Ask unless paired
    // with an explicit request/requirement directed at the user.
    const ownerPatterns = [
      /\b(?:action\s+proprietaire|owner-only|identifiants?\s+requis|connecte-toi|autorise\s+oauth|authorize\s+oauth|please\s+(?:provide|share|enter|sign\s+in|log\s+in)|peux-tu\s+(?:me\s+)?(?:donner|fournir|partager|confirmer)|merci\s+de\s+(?:fournir|confirmer|te\s+connecter))\b/i,
      /\b(?:fournis|donne|entre|saisis|partage|manque|requis(?:e)?|manquant(?:e)?|besoin\s+d['’]|provide|enter|share|required|missing|need(?:s)?\s+(?:your|the|a))\b[^\n.!?;]{0,40}\b(?:mot\s+de\s+passe|cle\s+api|api\s+key)\b/i,
      /\b(?:mot\s+de\s+passe|cle\s+api|api\s+key)\b[^\n.!?;]{0,30}\b(?:requis(?:e)?|manquant(?:e)?|demande(?:e)?|obligatoire|required|missing|needed)\b/i,
    ];
    return ownerPatterns.some(re => re.test(ascii));
  }

  function parseRateLimitBanner(text, nowMs) {
    const raw = String(text || '').replace(/\s+/g, ' ').trim();
    if (!raw || raw.length > 320) return null;
    const ascii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
    // DOM textContent often glues adjacent flex/link nodes without spaces (e.g. "Limit reached · Resets at 01:03See usage"
    // or "Limit reachedResets at 01:03"). Split digit/word -> Capitalized UI label transitions while keeping units/meridiems intact.
    const normAscii = ascii
      .replace(/(\d)(?=[A-Za-z])/g, (m, d, off, str) => {
        const next = str.slice(off + 1);
        return (!/^(?:am|pm|h\d|hr|hrs|min|mins|sec|secs|s\b|m\b|h\b)/i.test(next) && /^[A-Z]/.test(next)) ? `${d} ` : d;
      })
      .replace(/([a-z])(?=[A-Z])/g, '$1 ')
      .replace(/(^|[\s\d])(AM|PM)(?=[A-Z][a-z])/g, '$1$2 ');
    const isLimit = /\b(?:limit\s+reached|usage\s+limit\s+reached|message\s+limit\s+reached|you(?:'ve|\s+have)\s+reached\s+(?:your|the)\s+(?:\w+\s+)?limit|limite\s+atteinte|vous\s+avez\s+atteint\s+(?:votre|la)\s+limite|quota\s+(?:atteint|exceeded|reached|epuise)|limite\s+d['’]utilisation|limite\s+de\s+messages)\b/i.test(normAscii);
    if (!isLimit) return null;

    const now = Number.isFinite(nowMs) ? Number(nowMs) : Date.now();
    const SAFETY_PAD_SEC = 15;
    let resetAtMs = 0;
    let waitSeconds = 0;
    let resetLabel = '';

    // Relative form: "Resets in 2 hours 15 minutes", "Reinitialisation dans 45 min"
    const rel = normAscii.match(/\b(?:resets?|available|try\s+again|reinitialis\w*|disponible|reprend\w*)\s+(?:in|dans)\s+(?:(\d+)\s*(?:h|hr|hrs|hour|hours|heure|heures)\s*)?(?:(\d+)\s*(?:m|min|mins|minute|minutes))?/i);
    if (rel && (rel[1] || rel[2])) {
      const hrs = Number(rel[1] || 0);
      const mins = Number(rel[2] || 0);
      const totalSec = hrs * 3600 + mins * 60;
      if (totalSec > 0 && totalSec <= 86400) {
        waitSeconds = Math.min(86400, totalSec + SAFETY_PAD_SEC);
        resetAtMs = now + waitSeconds * 1000;
        const d = new Date(resetAtMs);
        resetLabel = `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
      }
    }

    // Absolute clock form: "Resets at 21:03", "Resets at 9:03 PM", "Reinitialisation a 21h03", "until 21:03"
    if (!waitSeconds) {
      const abs = normAscii.match(/\b(?:resets?|available|reinitialis\w*|disponible|jusqu['’]a|until|back)\s*(?:at|a|@)?\s*(\d{1,2})(?:[:h](\d{2}))?\s*(am|pm)?\b/i);
      if (abs && (abs[2] != null || abs[3])) {
        let hh = Number(abs[1]);
        const mm = Number(abs[2] || 0);
        const meridiem = abs[3] ? abs[3].toLowerCase() : '';
        if (meridiem === 'pm' && hh >= 1 && hh <= 11) hh += 12;
        if (meridiem === 'am' && hh === 12) hh = 0;
        if (hh >= 0 && hh <= 23 && mm >= 0 && mm <= 59) {
          const target = new Date(now);
          target.setHours(hh, mm, SAFETY_PAD_SEC, 0);
          // If the clock time already passed by more than 2 minutes today, assume tomorrow
          if (target.getTime() <= now - 120000) {
            target.setDate(target.getDate() + 1);
          }
          const diffSec = Math.ceil((target.getTime() - now) / 1000);
          waitSeconds = Math.max(SAFETY_PAD_SEC, Math.min(86400, diffSec));
          resetAtMs = now + waitSeconds * 1000;
          resetLabel = `${String(hh).padStart(2, '0')}:${String(mm).padStart(2, '0')}`;
        }
      }
    }

    return {
      limited: true,
      rawText: raw.slice(0, 160),
      resetAtMs,
      waitSeconds,
      resetLabel,
    };
  }

  const POLLING_TOOL_NAMES = new Set([
    'job_status',
    'list_jobs',
    'check_access_request',
  ]);

  const FREQ_THROTTLE_FR = 'messages?\\s+trop\\s+frequent(?:e?s)?|requetes?\\s+trop\\s+frequent(?:e?s)?|envoyez?\\s+des\\s+messages?\\s+trop\\s+(?:vite|rapidement|frequemment)|trop\\s+de\\s+(?:messages|requetes|demandes)|ralentissez|veuillez\\s+patienter\\s+avant\\s+d[\'\u2019]envoyer';
  const FREQ_THROTTLE_EN = "(?:sending\\s+)?messages?\\s+too\\s+(?:fast|quick(?:ly)?|frequent(?:ly)?)|sending\\s+too\\s+(?:fast|quick(?:ly)?|many)|too\\s+many\\s+(?:messages|requests)|slow\\s+down(?:,\\s*you(?:'re|\\s+are)\\s+sending)?";
  const FREQ_THROTTLE_ZH = '\u53d1\u9001\u6d88\u606f\u8fc7\u4e8e\u9891\u7e41|\u6d88\u606f\u8fc7\u4e8e\u9891\u7e41|\u8bf7\u6c42\u8fc7\u4e8e\u9891\u7e41|\u64cd\u4f5c\u8fc7\u4e8e\u9891\u7e41|\u53d1\u9001\u592a\u5feb|\u8bf7\u6c42\u592a\u9891\u7e41';
  const FREQ_THROTTLE_RE = new RegExp(`\\b(?:${FREQ_THROTTLE_FR}|${FREQ_THROTTLE_EN}|rate[\\s-]*limit(?:ed)?(?:\\s+exceeded)?)\\b`, 'i');
  const FREQ_THROTTLE_ZH_RE = new RegExp(FREQ_THROTTLE_ZH);
  // A flood notice shown in place of an answer opens with the notice itself.
  const FREQ_THROTTLE_TURN_RE = new RegExp(
    `^\\W*(?:(?:error|erreur|sorry|desole|oops|oups|http|429)\\b\\W*)*(?:(?:you|vous)\\b[^.!?]{0,30}?\\b)?(?:${FREQ_THROTTLE_FR}|${FREQ_THROTTLE_EN}|rate[\\s-]*limit(?:ed)?\\s+(?:exceeded|reached|hit))\\b`,
    'i'
  );
  const FREQ_THROTTLE_TURN_ZH_RE = new RegExp(`^.{0,6}(?:${FREQ_THROTTLE_ZH})`);

  /** Same notice read from a model turn: an answer that merely talks about rate limits is an answer. */
  function parseTurnFrequencyThrottle(text, opts) {
    const raw = String(text || '').replace(/\s+/g, ' ').trim();
    const ascii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
    if (/\[REBOUND_|<rebound_/i.test(raw) || !(FREQ_THROTTLE_TURN_RE.test(ascii) || FREQ_THROTTLE_TURN_ZH_RE.test(raw))) return null;
    return parseFrequencyThrottle(raw, opts);
  }

  /**
   * Detects short anti-flood / send-frequency rate-limit notices across FR/EN/ZH
   * (e.g. DeepSeek "Messages trop frequentes. Veuillez reessayer plus tard.",
   * "You are sending messages too quickly", "Too many requests", "发送消息过于频繁").
   * Returns a progressive cooldown plan instead of immediate retry spam or hard stop.
   */
  function parseFrequencyThrottle(text, opts) {
    const raw = String(text || '').replace(/\s+/g, ' ').trim();
    if (!raw || raw.length > 260) return null;
    if (isManualStopBannerText(raw)) return null;
    if (parseRateLimitBanner(raw)) return null;
    const ascii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
    if (!FREQ_THROTTLE_RE.test(ascii) && !FREQ_THROTTLE_ZH_RE.test(raw)) return null;

    const o = opts || {};
    const streak = Math.max(0, Number(o.streak || 0) || 0);
    const ladder = [25, 45, 90, 150, 240];
    let waitSeconds = ladder[Math.min(streak, ladder.length - 1)];

    // Honor an explicit short wait hint if the notice specifies one (e.g. "try again in 60 seconds").
    const expMatch = ascii.match(/\b(?:in|dans|after|apres|for|pendant)\s+(\d{1,3})\s*(s|sec|secs|secondes?|seconds?|m|min|mins|minutes?)\b/i);
    if (expMatch) {
      const n = parseInt(expMatch[1], 10);
      if (Number.isFinite(n) && n > 0) {
        const unit = String(expMatch[2] || 's').toLowerCase();
        const sec = unit.startsWith('m') ? n * 60 : n;
        waitSeconds = Math.max(15, Math.min(300, sec + 5));
      }
    }

    return {
      limited: true,
      throttled: true,
      isFrequencyThrottle: true,
      rawText: raw.slice(0, 160),
      resetAtMs: (Number.isFinite(o.nowMs) ? Number(o.nowMs) : Date.now()) + waitSeconds * 1000,
      waitSeconds,
      resetLabel: '',
      streak,
      reason: `frequency_throttle (${waitSeconds}s, #${streak + 1})`,
    };
  }

  /**
   * Layer 1 (Account Shield): Critical hard-stop detector for account suspension / policy violation
   * banners, CAPTCHA / Cloudflare Turnstile human verification, and unusual-activity warnings
   * across FR/EN/ZH. Never retries; parses explicit unlock timestamps when present.
   */
  const SHIELD_MONTH_MAP = Object.freeze({
    jan: 0, january: 0, janvier: 0, janv: 0,
    feb: 1, february: 1, fevrier: 1, fevr: 1, fev: 1,
    mar: 2, march: 2, mars: 2,
    apr: 3, april: 3, avril: 3, avr: 3,
    may: 4, mai: 4,
    jun: 5, june: 5, juin: 5,
    jul: 6, july: 6, juillet: 6, juil: 6,
    aug: 7, august: 7, aout: 7,
    sep: 8, sept: 8, september: 8, septembre: 8,
    oct: 9, october: 9, octobre: 9,
    nov: 10, november: 10, novembre: 10,
    dec: 11, december: 11, decembre: 11,
  });

  function parseAccountLockUntilMs(asciiText, nowMs) {
    const now = Number.isFinite(Number(nowMs)) ? Number(nowMs) : Date.now();
    const s = String(asciiText || '');

    // ISO date-time: 2026-12-26 19:32 or 2026/12/26 19:32
    const iso = s.match(/\b(20\d{2})[-/](\d{1,2})[-/](\d{1,2})(?:[T\s,]+(\d{1,2})[:h](\d{2}))?\b/i);
    if (iso) {
      const yr = parseInt(iso[1], 10);
      const mo = parseInt(iso[2], 10) - 1;
      const dy = parseInt(iso[3], 10);
      const hh = iso[4] != null ? parseInt(iso[4], 10) : 23;
      const mm = iso[5] != null ? parseInt(iso[5], 10) : 59;
      if (mo >= 0 && mo <= 11 && dy >= 1 && dy <= 31 && hh >= 0 && hh <= 23 && mm >= 0 && mm <= 59) {
        const dt = new Date(yr, mo, dy, hh, mm, 30, 0);
        if (dt.getTime() > now) {
          return {
            lockedUntilMs: dt.getTime(),
            untilLabel: `${yr}-${String(mo + 1).padStart(2, '0')}-${String(dy).padStart(2, '0')} ${String(hh).padStart(2, '0')}:${String(mm).padStart(2, '0')}`,
          };
        }
      }
    }

    // Month DD, YYYY HH:MM (e.g. "decembre 26, 2026 19:32" or "December 26, 2026 19:32")
    const mdy = s.match(/\b([a-z]{3,10})\.?\s+(\d{1,2})(?:st|nd|rd|th)?,?\s+(20\d{2})(?:[\s,]+(?:at|a)?\s*(\d{1,2})[:h](\d{2})\s*(am|pm)?)?\b/i);
    if (mdy) {
      const mo = SHIELD_MONTH_MAP[String(mdy[1] || '').toLowerCase()];
      const dy = parseInt(mdy[2], 10);
      const yr = parseInt(mdy[3], 10);
      let hh = mdy[4] != null ? parseInt(mdy[4], 10) : 23;
      const mm = mdy[5] != null ? parseInt(mdy[5], 10) : 59;
      const mer = String(mdy[6] || '').toLowerCase();
      if (mer === 'pm' && hh >= 1 && hh <= 11) hh += 12;
      if (mer === 'am' && hh === 12) hh = 0;
      if (mo != null && dy >= 1 && dy <= 31 && hh >= 0 && hh <= 23 && mm >= 0 && mm <= 59) {
        const dt = new Date(yr, mo, dy, hh, mm, 30, 0);
        if (dt.getTime() > now) {
          return {
            lockedUntilMs: dt.getTime(),
            untilLabel: `${yr}-${String(mo + 1).padStart(2, '0')}-${String(dy).padStart(2, '0')} ${String(hh).padStart(2, '0')}:${String(mm).padStart(2, '0')}`,
          };
        }
      }
    }

    // DD Month YYYY HH:MM (e.g. "26 decembre 2026 19:32")
    const dmy = s.match(/\b(\d{1,2})\s+([a-z]{3,10})\.?\s+(20\d{2})(?:[\s,]+(?:at|a)?\s*(\d{1,2})[:h](\d{2})\s*(am|pm)?)?\b/i);
    if (dmy) {
      const dy = parseInt(dmy[1], 10);
      const mo = SHIELD_MONTH_MAP[String(dmy[2] || '').toLowerCase()];
      const yr = parseInt(dmy[3], 10);
      let hh = dmy[4] != null ? parseInt(dmy[4], 10) : 23;
      const mm = dmy[5] != null ? parseInt(dmy[5], 10) : 59;
      const mer = String(dmy[6] || '').toLowerCase();
      if (mer === 'pm' && hh >= 1 && hh <= 11) hh += 12;
      if (mer === 'am' && hh === 12) hh = 0;
      if (mo != null && dy >= 1 && dy <= 31 && hh >= 0 && hh <= 23 && mm >= 0 && mm <= 59) {
        const dt = new Date(yr, mo, dy, hh, mm, 30, 0);
        if (dt.getTime() > now) {
          return {
            lockedUntilMs: dt.getTime(),
            untilLabel: `${yr}-${String(mo + 1).padStart(2, '0')}-${String(dy).padStart(2, '0')} ${String(hh).padStart(2, '0')}:${String(mm).padStart(2, '0')}`,
          };
        }
      }
    }

    return { lockedUntilMs: 0, untilLabel: '' };
  }

  function parseAccountRiskBanner(text, nowMs) {
    const raw = String(text || '').replace(/\s+/g, ' ').trim();
    if (!raw || raw.length < 10 || raw.length > 380) return null;
    if (isManualStopBannerText(raw)) return null;
    const ascii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
    const now = Number.isFinite(Number(nowMs)) ? Number(nowMs) : Date.now();

    const isSuspended = (
      /\b(?:votre\s+compte\s+(?:a\s+ete|est)\s+(?:suspendu|restreint|bloque|desactive)|compte\s+(?:temporairement\s+)?(?:suspendu|restreint|bloque|desactive)|infraction\s+aux?\s+politiques?\s+d['\u2019]utilisation|violation\s+(?:de\s+nos|des)\s+(?:politiques?|conditions?)\s+d['\u2019]utilisation)\b/i.test(ascii) ||
      /\b(?:your\s+account\s+(?:has\s+been|is)\s+(?:temporarily\s+)?(?:suspended|banned|disabled|restricted|locked|terminated)|account\s+(?:temporarily\s+)?(?:suspended|banned|restricted|locked|terminated)|due\s+to\s+(?:a\s+)?(?:policy|terms)\s+violation|violat(?:ed|ion\s+of)\s+(?:our\s+)?(?:usage\s+)?polic(?:y|ies)|terms\s+of\s+(?:use|service)\s+violation)\b/i.test(ascii) ||
      /(?:\u8d26\u53f7\u5df2\u88ab(?:\u6682\u505c|\u5c01\u7981|\u9650\u5236|\u51bb\u7ed3)|\u8fdd\u53cd(?:\u4f7f\u7528)?\u653f\u7b56|\u8d26\u6237\u5df2\u88ab\u6682\u505c)/.test(raw)
    );
    if (isSuspended) {
      const parsedUntil = parseAccountLockUntilMs(ascii, now);
      const lockedUntilMs = parsedUntil.lockedUntilMs > now ? parsedUntil.lockedUntilMs : (now + 24 * 3600 * 1000);
      return {
        critical: true,
        kind: 'account_suspended',
        reason: parsedUntil.untilLabel
          ? `account_suspended (until ${parsedUntil.untilLabel})`
          : 'account_suspended (policy notice)',
        lockedUntilMs,
        untilLabel: parsedUntil.untilLabel,
        rawText: raw.slice(0, 200),
      };
    }

    const isCaptcha = (
      /\b(?:verify\s+(?:that\s+)?you\s+are\s+(?:a\s+)?human|human\s+verification|complete\s+(?:the\s+)?(?:captcha|security\s+check|verification)|cloudflare\s+turnstile|are\s+you\s+a\s+robot|verifiez\s+que\s+vous\s+etes\s+(?:un\s+)?humain|verification\s+humaine|controle\s+de\s+securite|resoudre\s+le\s+captcha)\b/i.test(ascii) ||
      /(?:\u4eba\u673a\u9a8c\u8bc1|\u8bf7\u5b8c\u6210\u5b89\u5168\u9a8c\u8bc1|\u8bf7\u8fdb\u884c\u9a8c\u8bc1)/.test(raw)
    );
    if (isCaptcha) {
      return {
        critical: true,
        kind: 'captcha_challenge',
        reason: 'captcha_challenge (human verification required)',
        lockedUntilMs: now + 15 * 60 * 1000,
        untilLabel: '',
        rawText: raw.slice(0, 200),
      };
    }

    const isUnusual = (
      /\b(?:unusual\s+activity(?:\s+detected)?|suspicious\s+activity(?:\s+detected)?|automated\s+behavior\s+detected|activite\s+(?:inhabituelle|suspecte)(?:\s+detectee)?|comportement\s+automatise\s+detecte)\b/i.test(ascii) ||
      /(?:\u68c0\u6d4b\u5230\u5f02\u5e38\u6d3b\u52a8|\u5f02\u5e38\u8bbf\u95ee|\u7591\u4f3c\u81ea\u52a8\u5316\u64cd\u4f5c)/.test(raw)
    );
    if (isUnusual) {
      return {
        critical: true,
        kind: 'unusual_activity',
        reason: 'unusual_activity (account safety pause)',
        lockedUntilMs: now + 30 * 60 * 1000,
        untilLabel: '',
        rawText: raw.slice(0, 200),
      };
    }

    return null;
  }

  const EDITABLE_SELECTOR = 'textarea, [contenteditable]:not([contenteditable="false"]), [role="textbox"]';

  /** True for the composer text, or a wrapper that contains some: what the user types is never a site notice. */
  function holdsDraft(el) {
    if (el.closest && el.closest(EDITABLE_SELECTOR)) return true;
    if (typeof el.querySelectorAll !== 'function') return false;
    return [...el.querySelectorAll(EDITABLE_SELECTOR)].some(e => Boolean(getEditableText(e)));
  }

  /** Text the site itself shows in `el`: what the user types and the conversation turns are left out. */
  function noticeTextOf(el, isUserContent) {
    if (!el.childNodes || !el.childNodes.length) return String(el.textContent || '');
    let out = '';
    for (const node of el.childNodes) {
      if (typeof node === 'string') out += node;
      else if (node.nodeType === 1) out += isUserContent(node) ? ' ' : noticeTextOf(node, isUserContent);
      else if (node.nodeType === 3) out += node.textContent || '';
    }
    return out;
  }

  function detectAccountRiskInDoc(doc, excludedTurnSelector, nowMs, adapter) {
    const root = doc || (typeof document !== 'undefined' ? document : null);
    if (!root || typeof root.querySelectorAll !== 'function') return null;
    const findTurns = name => {
      try { return adapter && typeof adapter[name] === 'function' ? [...(adapter[name](root) || [])] : []; } catch { return []; }
    };
    const userTurns = findTurns('findUserTurns');
    const modelTurns = findTurns('findModelTurns');
    const holds = (turns, el) => turns.some(t => t === el || Boolean(t && typeof t.contains === 'function' && t.contains(el)));
    const isUserContent = el => Boolean(
      (el.matches && (el.matches(EDITABLE_SELECTOR) || (excludedTurnSelector && el.matches(excludedTurnSelector)))) ||
      userTurns.includes(el) || modelTurns.includes(el)
    );
    const isExcluded = el => Boolean(
      !el ||
      (el.closest && el.closest(`#rebound-autocontinue-host, ${EDITABLE_SELECTOR}`)) ||
      holds(userTurns, el) ||
      // A site alert inside an answer is still the site speaking: generated text never carries role="alert".
      (!(el.getAttribute && /^alert/.test(el.getAttribute('role') || '')) &&
        (holds(modelTurns, el) || Boolean(excludedTurnSelector && el.closest && el.closest(excludedTurnSelector))))
    );
    for (const frame of root.querySelectorAll('iframe[src*="turnstile" i], iframe[src*="captcha" i], iframe[title*="challenge" i]')) {
      if (isExcluded(frame) || !isVisible(frame)) continue;
      return {
        critical: true,
        kind: 'captcha_challenge',
        reason: 'captcha_challenge (iframe)',
        lockedUntilMs: (Number.isFinite(Number(nowMs)) ? Number(nowMs) : Date.now()) + 15 * 60 * 1000,
        untilLabel: '',
        rawText: String((frame.getAttribute && (frame.getAttribute('title') || frame.getAttribute('src'))) || 'CAPTCHA iframe').slice(0, 160),
      };
    }
    const selectors = [
      '[role="alert"]',
      '[role="status"]',
      '[role="dialog"]',
      '[role="alertdialog"]',
      '[class*="suspend" i]',
      '[class*="restrict" i]',
      '[class*="captcha" i]',
      '[class*="banner" i]',
      '[class*="warning" i]',
      '[class*="notice" i]',
      '[class*="error" i]',
      'main p',
      'main div',
    ];
    const seen = new Set();
    for (const sel of selectors) {
      for (const el of root.querySelectorAll(sel)) {
        if (!el || seen.has(el)) continue;
        seen.add(el);
        if (isExcluded(el) || !isVisible(el)) continue;
        if (sel === 'main div' && el.children && el.children.length > 4) continue;
        const txt = noticeTextOf(el, isUserContent).replace(/\s+/g, ' ').trim();
        if (!txt || txt.length < 10 || txt.length > 380) continue;
        const hit = parseAccountRiskBanner(txt, nowMs);
        if (hit) return hit;
      }
    }
    return null;
  }

  // Layer 2 (Account Shield): Per-platform risk-calibrated pacing & sliding budget policies
  const ACCOUNT_SHIELD_PROFILES = Object.freeze({
    deepseek: Object.freeze({
      maxConcurrentTabs: 1,
      cap10m: 12,
      cap60m: 45,
      minGapSec: 9,
      jitterMinSec: 3,
      jitterMaxSec: 8,
      pollMinSec: 20,
      payloadSecPer4Kb: 1,
      payloadCapSec: 5,
    }),
    qwen: Object.freeze({
      maxConcurrentTabs: 2,
      cap10m: 15,
      cap60m: 55,
      minGapSec: 7,
      jitterMinSec: 2,
      jitterMaxSec: 6,
      pollMinSec: 15,
      payloadSecPer4Kb: 1,
      payloadCapSec: 4,
    }),
    claude: Object.freeze({
      maxConcurrentTabs: 2,
      cap10m: 20,
      cap60m: 70,
      minGapSec: 4,
      jitterMinSec: 1,
      jitterMaxSec: 4,
      pollMinSec: 12,
      payloadSecPer4Kb: 0.5,
      payloadCapSec: 3,
    }),
    gemini: Object.freeze({
      maxConcurrentTabs: 3,
      cap10m: 25,
      cap60m: 90,
      minGapSec: 3,
      jitterMinSec: 1,
      jitterMaxSec: 3,
      pollMinSec: 10,
      payloadSecPer4Kb: 0.5,
      payloadCapSec: 2,
    }),
  });

  function normalizeShieldProfile(raw) {
    const v = String(raw || '').trim().toLowerCase();
    if (v === 'cautious' || v === 'strict' || v === 'prudent') return 'cautious';
    if (v === 'free' || v === 'open' || v === 'libre' || v === 'off') return 'free';
    return 'balanced';
  }

  function getAccountShieldPolicy(adapterId, shieldProfile) {
    const id = String(adapterId || '').trim().toLowerCase();
    const base = ACCOUNT_SHIELD_PROFILES[id] || ACCOUNT_SHIELD_PROFILES.claude;
    const preset = normalizeShieldProfile(shieldProfile);
    if (preset === 'free') {
      return {
        preset,
        maxConcurrentTabs: Math.max(3, base.maxConcurrentTabs),
        cap10m: 0,
        cap60m: 0,
        minGapSec: 0,
        jitterMinSec: 0,
        jitterMaxSec: 0,
        pollMinSec: 0,
        payloadSecPer4Kb: 0,
        payloadCapSec: 0,
      };
    }
    if (preset === 'cautious') {
      return {
        preset,
        maxConcurrentTabs: 1,
        cap10m: Math.max(4, Math.floor(base.cap10m * 0.7)),
        cap60m: Math.max(15, Math.floor(base.cap60m * 0.7)),
        minGapSec: Math.max(base.minGapSec + 2, Math.floor(base.minGapSec * 1.4)),
        jitterMinSec: base.jitterMinSec + 1,
        jitterMaxSec: base.jitterMaxSec + 4,
        pollMinSec: base.pollMinSec + 5,
        payloadSecPer4Kb: base.payloadSecPer4Kb,
        payloadCapSec: base.payloadCapSec + 2,
      };
    }
    return Object.assign({ preset }, base);
  }

  /**
   * Non-uniform triangular / bell-shaped random jitter between minSec and maxSec
   * to avoid flat/metronomic bot timing distributions.
   */
  function computeBellJitterSec(minSec, maxSec, rng) {
    const lo = Math.max(0, Math.min(60, Math.round(Number(minSec || 0) || 0)));
    const hi = Math.max(lo, Math.min(60, Math.round(Number(maxSec || 0) || 0)));
    if (hi <= 0) return 0;
    if (hi === lo) return lo;
    const nextR = () => {
      const r = typeof rng === 'function' ? Number(rng()) : Math.random();
      return Number.isFinite(r) ? Math.max(0, Math.min(0.999999, r)) : 0.5;
    };
    const bell = (nextR() + nextR()) / 2;
    return Math.round(lo + bell * (hi - lo));
  }

  function pruneWindowLog(timestamps, windowMs, nowMs) {
    const now = Number.isFinite(Number(nowMs)) ? Number(nowMs) : Date.now();
    const cutoff = now - Math.max(1000, Number(windowMs || 3600000));
    if (!Array.isArray(timestamps)) return [];
    return timestamps
      .map(t => Number(t))
      .filter(t => Number.isFinite(t) && t > cutoff && t <= now + 60000)
      .sort((a, b) => a - b);
  }

  function evaluateAccountShieldBudget(actionTimestamps, throttleTimestamps, adapterId, shieldProfile, nowMs, opts) {
    const now = Number.isFinite(Number(nowMs)) ? Number(nowMs) : Date.now();
    const o = opts || {};
    const policy = getAccountShieldPolicy(adapterId, shieldProfile);
    const actions60 = pruneWindowLog(actionTimestamps, 3600000, now);
    const actions10 = actions60.filter(t => t > now - 600000);
    const throttles30 = pruneWindowLog(throttleTimestamps, 1800000, now);
    const lockedUntilMs = Number(o.lockedUntilMs || 0) || 0;
    const locked = lockedUntilMs > now;
    const lockRemainingSec = locked ? Math.max(1, Math.ceil((lockedUntilMs - now) / 1000)) : 0;

    let allowed = true;
    let waitSeconds = 0;
    let reason = '';
    if (locked) {
      allowed = false;
      waitSeconds = lockRemainingSec;
      reason = String(o.lockReason || 'account_locked');
    } else if (policy.cap10m > 0 && actions10.length >= policy.cap10m) {
      allowed = false;
      waitSeconds = Math.max(5, Math.ceil((actions10[0] + 600000 - now) / 1000));
      reason = `shield_cap_10m (${actions10.length}/${policy.cap10m})`;
    } else if (policy.cap60m > 0 && actions60.length >= policy.cap60m) {
      allowed = false;
      waitSeconds = Math.max(5, Math.ceil((actions60[0] + 3600000 - now) / 1000));
      reason = `shield_cap_60m (${actions60.length}/${policy.cap60m})`;
    }

    const temperature = locked
      ? 'locked'
      : (throttles30.length >= 2 || (policy.cap10m > 0 && actions10.length >= policy.cap10m) || (policy.cap60m > 0 && actions60.length >= policy.cap60m))
        ? 'red'
        : (throttles30.length === 1 || (policy.cap10m > 0 && actions10.length * 4 >= policy.cap10m * 3) || (policy.cap60m > 0 && actions60.length * 5 >= policy.cap60m * 4))
          ? 'orange'
          : ((policy.cap10m > 0 && actions10.length * 2 >= policy.cap10m) || (policy.cap60m > 0 && actions60.length * 2 >= policy.cap60m))
            ? 'yellow'
            : 'green';

    return {
      allowed,
      waitSeconds,
      reason,
      temperature,
      locked,
      lockedUntilMs: locked ? lockedUntilMs : 0,
      lockRemainingSec,
      count10m: actions10.length,
      cap10m: policy.cap10m,
      count60m: actions60.length,
      cap60m: policy.cap60m,
      throttle30m: throttles30.length,
      escalateSafeMode: throttles30.length >= 2 && policy.preset !== 'free',
      actions60,
      throttles30,
      policy,
    };
  }

  /**
   * Computes preventive anti-flood pacing (in seconds) before submitting <rebound_results>
   * on Chat-to-Agent surfaces (DeepSeek / Qwen). Enforces platform-calibrated min gap,
   * payload reading-time delay, non-uniform bell jitter, adaptive post-throttle gap,
   * and progressive polling backoff. Preserves backward compatibility when adapterId is omitted.
   */
  function computeToolBridgePacingSec(calls, opts) {
    const o = opts || {};
    const list = Array.isArray(calls) ? calls.filter(Boolean) : [];
    const results = Array.isArray(o.mergedResults) ? o.mergedResults : [];
    const nowMs = Number.isFinite(Number(o.nowMs)) ? Number(o.nowMs) : Date.now();
    const lastActionAt = Math.max(Number(o.lastActionAt || 0) || 0, Number(o.sharedLastActionAt || 0) || 0);
    const hasPlatformProfile = Boolean(o.adapterId);
    const policy = hasPlatformProfile ? getAccountShieldPolicy(o.adapterId, o.shieldProfile) : null;
    const defaultGap = policy ? (policy.preset === 'free' ? 4 : policy.minGapSec) : 4;
    const baseMinGapSec = Math.max(0, Math.min(60, Number(o.baseMinGapSec != null ? o.baseMinGapSec : defaultGap) || 0));
    const userMinDelaySec = Math.max(0, Math.min(300, Number(o.minDelaySec || 0) || 0));
    const adaptiveMinGapSec = Math.max(0, Math.min(60, Number(o.adaptiveMinGapSec || 0) || 0));

    let payloadDelaySec = 0;
    if (policy && policy.payloadSecPer4Kb > 0) {
      const payloadChars = Number(o.payloadChars || 0) || results.reduce((acc, r) => acc + String((r && r.text) || '').length, 0);
      payloadDelaySec = Math.min(
        policy.payloadCapSec,
        Math.floor((payloadChars / 4096) * policy.payloadSecPer4Kb)
      );
    }

    let jitterSec = 0;
    if (Number(o.jitterMaxSec || 0) > 0) {
      jitterSec = computeSafeJitterSec(o.jitterMaxSec, o.rng);
    } else if (policy && policy.jitterMaxSec > 0) {
      jitterSec = computeBellJitterSec(policy.jitterMinSec, policy.jitterMaxSec, o.rng);
    }

    const allPolling = list.length > 0 && list.every(c => c && c.valid && POLLING_TOOL_NAMES.has(String(c.tool || '').toLowerCase()));
    const resultStillRunning = results.some(r => {
      if (!r) return false;
      const t = String(r.text || '');
      return /\b(?:running|in_progress|pending|queued)\b/i.test(t) && !/\b(?:exited|completed|finished|failed|stopped)\b/i.test(t);
    });
    const sameCallRepeated = Boolean(o.currentToolCallSig && o.lastToolCallSig && o.currentToolCallSig === o.lastToolCallSig);
    const isActivePolling = Boolean(allPolling && (resultStillRunning || sameCallRepeated));

    const pollStreak = Math.max(0, Number(o.toolPollStreak || 0) || 0);
    const pollLadder = (policy && policy.pollMinSec >= 20)
      ? [20, 30, 45, 60, 75]
      : (policy && policy.pollMinSec >= 15)
        ? [15, 25, 35, 50, 65]
        : [10, 15, 25, 35, 45];
    const pollTargetSec = isActivePolling ? pollLadder[Math.min(pollStreak, pollLadder.length - 1)] : 0;

    const targetGapSec = Math.max(baseMinGapSec + payloadDelaySec, userMinDelaySec, adaptiveMinGapSec, pollTargetSec);
    const elapsedSec = lastActionAt > 0 ? Math.max(0, (nowMs - lastActionAt) / 1000) : targetGapSec;
    const remGapSec = lastActionAt > 0
      ? Math.max(0, Math.ceil(targetGapSec - elapsedSec))
      : Math.max(userMinDelaySec, pollTargetSec, payloadDelaySec);
    const waitSeconds = Math.min(300, remGapSec + (remGapSec > 0 || jitterSec > 0 ? jitterSec : 0));

    let reason = '';
    if (isActivePolling && pollTargetSec >= Math.max(baseMinGapSec + payloadDelaySec, userMinDelaySec, adaptiveMinGapSec)) {
      reason = `tool_poll_backoff (${waitSeconds}s, #${pollStreak + 1})`;
    } else if (adaptiveMinGapSec > baseMinGapSec + payloadDelaySec && adaptiveMinGapSec >= userMinDelaySec) {
      reason = `adaptive_antiflood (${waitSeconds}s)`;
    } else if (userMinDelaySec > 0 && userMinDelaySec >= baseMinGapSec + payloadDelaySec) {
      reason = `min_delay (${waitSeconds}s)`;
    } else if (waitSeconds > 0) {
      reason = policy && policy.preset !== 'free'
        ? `shield_pacing (${waitSeconds}s, ${policy.preset})`
        : `antiflood_gap (${waitSeconds}s)`;
    }

    return {
      waitSeconds,
      isActivePolling,
      nextPollStreak: isActivePolling ? Math.min(pollStreak + 1, 6) : 0,
      payloadDelaySec,
      jitterSec,
      reason,
    };
  }

  /**
   * Pure watchdog preventing the vignette from staying stuck in "Live" (`generating` or `awaiting_response`)
   * when a fallback spinner/aria-busy node leaks, a pending user turn stalls silently without streaming,
   * or `lastActedTurnEl` never sees a follow-up assistant turn.
   */
  function evaluateStuckLiveWatchdog(snapshot, tracker, opts) {
    const s = snapshot || {};
    const t = tracker || {};
    const o = opts || {};
    const nowMs = Number.isFinite(Number(o.nowMs)) ? Number(o.nowMs) : Date.now();
    const noStopStaleMs = Math.max(5000, Number(o.noStopStaleMs || 25000) || 25000);
    const pendingUserStaleMs = Math.max(8000, Number(o.pendingUserStaleMs || 35000) || 35000);
    const actedTurnStaleMs = Math.max(5000, Number(o.actedTurnStaleMs || 20000) || 20000);

    const thoughtExtra = (Number(s.thoughtLen || 0) > 0 || s.thoughtHash)
      ? `:${Number(s.thoughtLen || 0)}:${String(s.thoughtHash || '')}`
      : '';
    const domSig = `${Number(s.turnCount || 0)}:${Number(s.userCount || 0)}:${Number(s.lastTurnLen || 0)}:${String(s.lastTurnHash || '')}:${s.hasStopButton ? 1 : 0}${thoughtExtra}`;
    const changed = domSig !== String(t.lastDomSig || '');
    const sameMode = String(s.mode || '') === String(t.mode || '');
    const sinceMs = (changed || !sameMode || !Number(t.sinceMs)) ? nowMs : Number(t.sinceMs);
    const elapsedMs = Math.max(0, nowMs - sinceMs);
    const nextTracker = {
      mode: String(s.mode || ''),
      lastDomSig: domSig,
      sinceMs,
    };

    if (s.mode === 'generating' && !s.hasStopButton && elapsedMs >= noStopStaleMs) {
      return {
        action: 'clear_stale_generating',
        reason: `stale_generating_no_stop (${Math.round(elapsedMs / 1000)}s)`,
        elapsedMs,
        tracker: { mode: '', lastDomSig: domSig, sinceMs: nowMs },
      };
    }
    if (s.mode === 'pending_user' && !s.isGenerating && elapsedMs >= pendingUserStaleMs) {
      return {
        action: 'clear_stale_pending_user',
        reason: `stale_pending_user_turn (${Math.round(elapsedMs / 1000)}s)`,
        elapsedMs,
        tracker: { mode: '', lastDomSig: domSig, sinceMs: nowMs },
      };
    }
    if (s.mode === 'acted_turn' && !s.isGenerating && !s.pendingUserTurn && elapsedMs >= actedTurnStaleMs) {
      return {
        action: 'clear_stale_acted_turn',
        reason: `stale_acted_turn (${Math.round(elapsedMs / 1000)}s)`,
        elapsedMs,
        tracker: { mode: '', lastDomSig: domSig, sinceMs: nowMs },
      };
    }
    return { action: 'keep', reason: '', elapsedMs, tracker: nextTracker };
  }

  // ---- Native Usage / Quota Tracking (Gemini Web 5h/7d live + Claude.ai 90% banner) ----

  const SUPPORTED_QUOTA_PLATFORMS = Object.freeze([
    { id: 'gemini', name: 'Gemini Web', detail: '5h & 7d live quota + limit banner' },
    { id: 'claude', name: 'Claude.ai', detail: '90% usage warning banner (EN/FR) + limit banner' },
  ]);

  const PROMPT_PRESET_STORAGE_KEY = 'rebound_ac_prompt_preset_v1';

  function normalizePromptPreset(val) {
    return String(val || '').trim().toLowerCase() === 'dev' ? 'dev' : 'general';
  }

  function resolveProfileStorageKey(opts) {
    const o = opts || {};
    const rawProfile = String(o.profileId || o.profileName || '').trim();
    if (rawProfile) {
      return `profile:${rawProfile.toLowerCase().replace(/[^a-z0-9._-]+/g, '_')}`;
    }
    const host = String(o.hostname || (typeof location !== 'undefined' ? location.hostname : '') || 'web').toLowerCase();
    const acct = String(o.accountId || '').trim();
    return acct ? `${host}:u${acct}` : `${host}:default`;
  }

  async function loadPromptPresetForProfile(deps) {
    const d = deps || {};
    const profileKey = resolveProfileStorageKey(d);
    const chromeStorage = d.chromeStorage || (typeof chrome !== 'undefined' && chrome.storage && chrome.storage.local ? chrome.storage.local : null);
    // 1. Extension mode: chrome.storage.local is natively isolated per Chrome profile.
    if (chromeStorage && typeof chromeStorage.get === 'function') {
      try {
        const res = await new Promise(resolve => {
          let settled = false;
          const finish = v => { if (!settled) { settled = true; resolve(v || {}); } };
          try {
            const ret = chromeStorage.get([PROMPT_PRESET_STORAGE_KEY], finish);
            if (ret && typeof ret.then === 'function') ret.then(finish, () => finish({}));
          } catch {
            finish({});
          }
        });
        const stored = res && res[PROMPT_PRESET_STORAGE_KEY];
        if (typeof stored === 'string' && stored) {
          return { preset: normalizePromptPreset(stored), source: 'chrome.storage.local', profileKey };
        }
        if (stored && typeof stored === 'object' && typeof stored[profileKey] === 'string') {
          return { preset: normalizePromptPreset(stored[profileKey]), source: 'chrome.storage.local', profileKey };
        }
      } catch { /* fallback below */ }
    }
    // 2. CDP mode: ask Rust bridge for profile-scoped preset.
    const cdpSend = d.cdpSend || (typeof window !== 'undefined' && typeof window.__reboundCdpSend === 'function' ? window.__reboundCdpSend : null);
    if (typeof cdpSend === 'function') {
      try {
        const resp = await cdpSend({ type: 'GET_AUTOCONTINUE_PROFILE_PREFS', profileKey });
        if (resp && resp.ok && resp.promptPreset) {
          return {
            preset: normalizePromptPreset(resp.promptPreset),
            source: 'cdp_profile_prefs',
            profileKey: resp.profileKey || profileKey,
          };
        }
      } catch { /* fallback below */ }
    }
    // 3. Last resort: localStorage (origin-scoped, also isolated per Chrome profile).
    const ls = d.localStorage || (typeof localStorage !== 'undefined' ? localStorage : null);
    if (ls && typeof ls.getItem === 'function') {
      try {
        const raw = ls.getItem(`${PROMPT_PRESET_STORAGE_KEY}:${profileKey}`) || ls.getItem(PROMPT_PRESET_STORAGE_KEY);
        if (raw) return { preset: normalizePromptPreset(raw), source: 'localStorage', profileKey };
      } catch { /* ignore */ }
    }
    return { preset: DEFAULT_CONFIG.promptPreset, source: 'default', profileKey };
  }

  async function savePromptPresetForProfile(preset, deps) {
    const clean = normalizePromptPreset(preset);
    const d = deps || {};
    const profileKey = resolveProfileStorageKey(d);
    let savedTo = [];
    const chromeStorage = d.chromeStorage || (typeof chrome !== 'undefined' && chrome.storage && chrome.storage.local ? chrome.storage.local : null);
    if (chromeStorage && typeof chromeStorage.set === 'function') {
      try {
        await new Promise(resolve => {
          let settled = false;
          const finish = () => { if (!settled) { settled = true; resolve(); } };
          try {
            const ret = chromeStorage.set({ [PROMPT_PRESET_STORAGE_KEY]: clean }, finish);
            if (ret && typeof ret.then === 'function') ret.then(finish, finish);
          } catch {
            finish();
          }
        });
        savedTo.push('chrome.storage.local');
      } catch { /* ignore */ }
    }
    const cdpSend = d.cdpSend || (typeof window !== 'undefined' && typeof window.__reboundCdpSend === 'function' ? window.__reboundCdpSend : null);
    if (typeof cdpSend === 'function') {
      try {
        const resp = await cdpSend({ type: 'SET_AUTOCONTINUE_PROFILE_PREFS', profileKey, promptPreset: clean });
        if (resp && resp.ok) savedTo.push('cdp_profile_prefs');
      } catch { /* ignore */ }
    }
    const ls = d.localStorage || (typeof localStorage !== 'undefined' ? localStorage : null);
    if (ls && typeof ls.setItem === 'function') {
      try {
        ls.setItem(`${PROMPT_PRESET_STORAGE_KEY}:${profileKey}`, clean);
        ls.setItem(PROMPT_PRESET_STORAGE_KEY, clean);
        savedTo.push('localStorage');
      } catch { /* ignore */ }
    }
    return { preset: clean, profileKey, savedTo };
  }

  function extractFirstJsonArray(text, startIdx) {
    const s = String(text || '');
    const start = Number.isFinite(startIdx) ? startIdx : s.indexOf('[');
    if (start < 0 || start >= s.length) return null;
    let depth = 0;
    let inStr = false;
    let esc = false;
    for (let i = start; i < s.length; i++) {
      const c = s[i];
      if (esc) { esc = false; continue; }
      if (inStr && c === '\\') { esc = true; continue; }
      if (c === '"') { inStr = !inStr; continue; }
      if (inStr) continue;
      if (c === '[') depth++;
      else if (c === ']' && --depth === 0) return s.slice(start, i + 1);
    }
    return null;
  }

  function parseGeminiUsageResponse(text) {
    const raw = String(text || '');
    if (!raw || !raw.includes('jSf9Qc')) return null;
    const start = raw.indexOf('[');
    if (start === -1) return null;
    try {
      const block = extractFirstJsonArray(raw, start);
      if (!block) return null;
      const outer = JSON.parse(block);
      if (!Array.isArray(outer) || !outer[0] || typeof outer[0][2] !== 'string') return null;
      const inner = JSON.parse(outer[0][2]);
      const limits = Array.isArray(inner) ? inner[1] : null;
      if (!Array.isArray(limits)) return null;
      const result = {
        remaining5h: null,
        ratio5h: null,
        pct5h: null,
        resetTime5h: null,
        remaining7d: null,
        ratio7d: null,
        pct7d: null,
        resetTime7d: null,
      };
      for (const entry of limits) {
        if (!Array.isArray(entry)) continue;
        if (entry[2] === 1) {
          result.remaining5h = entry[0];
          result.ratio5h = entry[1];
          result.resetTime5h = entry[3] && entry[3][0] ? entry[3][0][0] : null;
        } else if (entry[2] === 2) {
          result.remaining7d = entry[0];
          result.ratio7d = entry[1];
          result.resetTime7d = entry[3] && entry[3][0] ? entry[3][0][0] : null;
        }
      }
      const validRatio = r => typeof r === 'number' && Number.isFinite(r) && r >= 0 && r <= 10;
      if (!validRatio(result.ratio5h) && !validRatio(result.ratio7d)) return null;
      if (validRatio(result.ratio5h)) result.pct5h = Math.round(result.ratio5h * 100);
      if (validRatio(result.ratio7d)) result.pct7d = Math.round(result.ratio7d * 100);
      return result;
    } catch {
      return null;
    }
  }

  function getGeminiAccountContext(pathname) {
    const path = String(pathname || (typeof location !== 'undefined' ? location.pathname : '') || '/');
    const m = path.match(/^\/u\/(\d+)(\/|$)/);
    const accountId = m ? m[1] : '0';
    const accountPrefix = accountId === '0' ? '' : `/u/${accountId}`;
    const accountSuffix = accountId === '0' ? '' : `_u${accountId}`;
    return {
      accountId,
      accountPrefix,
      accountSuffix,
      apiUrl: `https://gemini.google.com${accountPrefix}/_/BardChatUi/data/batchexecute?rpcids=jSf9Qc&source-path=/usage`,
      dataKey: `reboundGeminiUsageData${accountSuffix}`,
      fetchTimeKey: `reboundGeminiUsageFetchTime${accountSuffix}`,
    };
  }

  function formatUsageResetCountdown(resetTimeSec, nowMs) {
    if (!resetTimeSec) return '';
    const now = Number.isFinite(nowMs) ? Number(nowMs) : Date.now();
    const diffSec = Math.floor(Number(resetTimeSec) - now / 1000);
    if (diffSec <= 0) return 'Resetting soon...';
    const d = Math.floor(diffSec / 86400);
    const h = Math.floor((diffSec % 86400) / 3600);
    const m = Math.floor((diffSec % 3600) / 60);
    if (d > 0) return `${d}d ${h}h ${m}m`;
    if (h > 0) return `${h}h ${m}m`;
    return `${Math.max(1, m)}m`;
  }

  function parseClaudeUsageWarningBanner(text) {
    const raw = String(text || '').replace(/\s+/g, ' ').trim();
    if (!raw || raw.length > 320) return null;
    const ascii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
    // Weekly / 7-day quota banners are informational only and must never trigger session wrap-up.
    const mentionsWeekly = /\b(?:weekly|hebdomadaire|7[\s-]*day|7\s*jours?)\b/i.test(ascii);
    const mentionsShortWindow = /\b(?:5[\s-]*hour|5\s*heures?|session)\b/i.test(ascii);
    if (mentionsWeekly && !mentionsShortWindow) return null;
    // 1. Explicit percentage usage warning (EN & FR):
    // e.g. "You've used 90% of your session limit", "90% of your usage limit", "Vous avez utilise 90 % de votre limite"
    const pctMatch = ascii.match(/\b(\d{2,3})\s*%\s*(?:of\s+(?:your\s+)?(?:(?:5[\s-]*hour|daily|session|usage|message|claude|plan)\s+)*limit|de\s+(?:votre\s+|la\s+)?(?:limite|quota)(?:\s+d['’]utilisation|\s+de\s+(?:session|messages|5\s*heures))?)/i)
      || ascii.match(/\b(?:used|atteint|utilise|consomme)\s+(\d{2,3})\s*%\b/i);
    if (pctMatch) {
      const pct = Math.min(100, Math.max(0, parseInt(pctMatch[1], 10)));
      if (pct >= 80 && /\b(limit|limite|quota|usage|utilisation|session|message|messages|claude|5[\s-]*hour)\b/i.test(ascii)) {
        return {
          matched: true,
          pct,
          source: 'claude_banner',
          rawText: raw.slice(0, 180),
        };
      }
    }
    // 2. Qualitative near-limit / approaching-limit banners (EN & FR):
    const nearLimitRe = /\b(?:approaching\s+(?:your\s+)?(?:usage|session|message|5[\s-]*hour)?\s*limit|near\s+(?:your\s+)?(?:usage|session|message)\s*limit|only\s+\d+\s+messages?\s+(?:left|remaining)|few\s+messages?\s+(?:left|remaining)|vous\s+approchez\s+de\s+(?:votre|la)\s+limite(?:\s+d['’]utilisation|\s+de\s+session)?|plus\s+que\s+(?:\d+|quelques)\s+messages?\s+restants?)\b/i;
    if (nearLimitRe.test(ascii)) {
      return {
        matched: true,
        pct: 90,
        source: 'claude_banner',
        rawText: raw.slice(0, 180),
      };
    }
    return null;
  }

  function parseModelDowngradeBanner(text) {
    const raw = String(text || '').replace(/\s+/g, ' ').trim();
    if (!raw || raw.length > 360) return null;
    const ascii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
    const downgradePatterns = [
      /\b(?:switched|switching|falling\s+back|fell\s+back|downgraded|moved|reverted)\s+(?:you\s+)?to\s+(?:a\s+)?(?:gemini\s+)?(?:flash|fast|lite|mini|standard|smaller|basic|other|default)\b/i,
      /\b(?:continuing|responses?\s+will\s+use|now\s+using|using)\s+(?:gemini\s+)?(?:flash|fast|lite|mini|a\s+(?:smaller|faster|standard|basic)\s+model|another\s+model)\b/i,
      /\b(?:limit|quota)\s+(?:reached|exceeded|hit)\b[\s\S]{0,120}\b(?:flash|fast|lite|mini|standard|smaller|other|basic|fallback|autre\s+modele|modele\s+(?:rapide|standard|inferieur|leger))\b/i,
      /\b(?:bascule|passage|passe|utilise(?:r|z)?\s+desormais|continue(?:r|z)?\s+avec)\s+(?:vers|sur|au|avec)?\s*(?:un\s+|le\s+)?(?:modele\s+(?:rapide|standard|inferieur|leger|de\s+secours|plus\s+petit)|gemini\s+flash|flash|fast)\b/i,
    ];
    if (!downgradePatterns.some(re => re.test(ascii))) return null;
    return {
      downgraded: true,
      detail: raw.slice(0, 140),
      reason: `model_downgraded (${raw.slice(0, 90)})`,
    };
  }

  // Auto never stops at a limit without its closing message: the work would be left with nothing saved.
  // classifyTurnState() says what the situation is, this says what must go out before Auto obeys it.
  // Returns the decision to follow; `needsFreeModel` = nothing can be sent before another model is taken.
  const CLOSING_FIRST_STATES = new Set(['quota_exhausted', 'model_downgraded', 'stagnated', 'error_limit']);

  function closingBeforeStop(decision, history) {
    const hist = history || {};
    if (!decision || hist.autoWrapUpEnabled === false) return decision;
    const atLimit = decision.state === 'rate_limit' && !decision.isFrequencyThrottle && !/^frequency_/.test(String(decision.reason || ''));
    if (hist.sessionWrapUpSent && !hist.closingUnanswered) {
      return atLimit ? { state: 'wrap_up_done', action: 'stop', reason: 'auto_wrap_up_completed' } : decision;
    }
    const resend = Boolean(hist.closingUnanswered) && (decision.state === 'wrap_up_done' || decision.state === 'transient_error');
    const due = Boolean(hist.closingDue) && decision.action !== 'stop' && decision.action !== 'wait';
    const wanted = resend || due || (decision.action === 'stop' && CLOSING_FIRST_STATES.has(decision.state));
    if (atLimit || (wanted && hist.limited)) return Object.assign({}, decision, { needsFreeModel: true });
    if (!wanted) return decision;
    return {
      state: 'needs_wrap_up',
      action: 'send_prompt',
      reason: `closing_before_stop (${decision.reason || decision.state})`,
      isWrapUp: true,
      closingReason: String(hist.closingDue || (resend ? 'resend' : decision.state)),
      quotaEval: decision.quotaEval,
    };
  }

  function resolveEffectiveUsageQuota(snapshot, config, nextIndex) {
    const snap = snapshot || {};
    const cfg = config || {};
    const wrapEnabled = !(cfg.autoWrapUpEnabled === false);
    const threshold = Math.max(50, Math.min(99, Number(cfg.autoWrapUpPct || DEFAULT_CONFIG.autoWrapUpPct) || 90));
    const stepNum = Number(nextIndex || 1);
    const maxCons = normalizeTurnCap(cfg.maxConsecutive, DEFAULT_CONFIG.maxConsecutive);
    const turnPct = maxCons > 0 ? Math.round((stepNum / maxCons) * 100) : 0;
    const ctxPct = Number(snap.contextPct || 0) || 0;
    const uq = snap.usageQuota && typeof snap.usageQuota === 'object' ? snap.usageQuota : null;
    const uqSource = uq ? String(uq.source || 'usage_quota') : '';
    // Weekly / 7d quotas are displayed for visibility only — never trigger session wrap-up.
    const isWeeklyOnlyQuota = uqSource === 'gemini_7d' || uqSource === 'weekly' || Boolean(uq && uq.isWeekly);
    const uqPct = (!isWeeklyOnlyQuota && uq && Number.isFinite(Number(uq.pct))) ? Math.round(Number(uq.pct)) : 0;

    let pct = 0;
    let source = 'none';
    let detail = '';

    if (uqPct > 0 && uqPct >= ctxPct && uqPct >= turnPct) {
      pct = uqPct;
      source = uqSource || 'usage_quota';
      detail = String(uq.detail || uq.rawText || '');
    } else if (ctxPct > 0 && ctxPct >= turnPct) {
      pct = ctxPct;
      source = 'context';
    } else if (turnPct > 0) {
      pct = turnPct;
      source = 'turns';
    }

    const isLiveQuota = source === 'gemini_5h' || source === 'claude_banner' || source === 'usage_quota';
    // At >=98% on a live usage quota, sending even one more message risks triggering a silent downgrade to a lower model.
    const exhausted = Boolean(wrapEnabled && isLiveQuota && pct >= 98);

    return {
      pct,
      threshold,
      wrapEnabled,
      triggered: Boolean(wrapEnabled && pct >= threshold),
      isLiveQuota,
      exhausted,
      source,
      detail,
      stepNum,
      maxCons,
    };
  }

  function formatCountdownCompact(sec) {
    const s = Math.max(1, Math.ceil(Number(sec || 0)));
    if (s < 60) return `${s}s`;
    if (s < 3600) return `${Math.ceil(s / 60)}m`;
    const h = Math.floor(s / 3600);
    const m = Math.ceil((s % 3600) / 60);
    if (m >= 60) return `${h + 1}h00m`;
    return `${h}h${String(m).padStart(2, '0')}m`;
  }

  function isMcpConnectingText(text) {
    const raw = String(text || '').trim();
    if (!raw || raw.length > 220) return false;
    const lines = raw.split(/\r?\n/).map(l => l.replace(/\s+/g, ' ').trim()).filter(Boolean);
    const chromeLineRe = /^(?:gemini|assistant|thinking|show\s+thinking|hide\s+thinking|answer\s+now|repondre\s+maintenant|afficher\s+la\s+reflexion|masquer\s+la\s+reflexion|[•·.:…\s]+)$/i;
    const connLineRe = /^(?:[•·.:…\-\s]*)?(?:connecting\s+to|connexion\s+a|calling\s+tool|appel\s+de\s+l['’]outil|running\s+tool|execution\s+de\s+l['’]outil)\b/i;
    let sawConn = false;
    for (const line of lines) {
      const ascii = line.normalize ? line.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : line;
      if (connLineRe.test(ascii)) {
        sawConn = true;
        continue;
      }
      if (chromeLineRe.test(ascii)) continue;
      return false;
    }
    return sawConn;
  }

  function isManualStopBannerText(text) {
    const raw = String(text || '').replace(/\s+/g, ' ').trim();
    if (!raw || raw.length > 140) return false;
    const ascii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
    return /^(you stopped (this )?response|response stopped|generation stopped|stopped by user|vous avez arrete cette reponse|reponse arretee|generation arretee|generation interrompue|arrete par l['’]utilisateur|arret volontaire)\b[.!\s]*$/i.test(ascii)
      || /\b(you stopped this response|vous avez arrete cette reponse)\b/i.test(ascii);
  }

  function isTransientErrorText(text) {
    const raw = String(text || '').trim();
    if (!raw) return false;
    if (isManualStopBannerText(raw)) return false;
    if (parseRateLimitBanner(raw)) return false;
    if (parseFrequencyThrottle(raw)) return false;
    const ascii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
    return /(something went wrong|une erreur s'est produite|network error|erreur reseau|try again|reessayer|temporarily unavailable|rate limit|too many requests|connection lost|connexion perdue|failed to generate)/i.test(ascii);
  }

  function isRetryableErrorText(text) {
    const raw = String(text || '').trim();
    if (!raw) return false;
    if (isManualStopBannerText(raw)) return false;
    if (parseRateLimitBanner(raw)) return false;
    if (parseFrequencyThrottle(raw)) return false;
    if (isTransientErrorText(raw)) return true;
    const ascii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
    return /(server is busy|serveur.*occupe|service unavailable|service indisponible|\u670d\u52a1\u5668\u7e41\u5fd9)/i.test(ascii);
  }

  /** A "Continue" button of the site: in the last answer or below it in the conversation column, never in a dialog, menu or older answer. */
  function findAnswerContinueButton(root, adapter, selector, isContinue) {
    const turns = adapter.findModelTurns(root);
    const lastTurn = turns[turns.length - 1] || null;
    const holds = (el, inner) => el === inner || Boolean(el && typeof el.contains === 'function' && el.contains(inner));
    const excluded = '#rebound-autocontinue-host, [role="dialog"], [role="alertdialog"], [aria-modal="true"], [class*="cookie"], [class*="consent"], nav, header, aside';
    const composer = lastTurn ? adapter.findComposer(root) : null;
    let column = lastTurn ? lastTurn.parentElement : null;
    for (let p = composer; p; p = p.parentElement) {
      if (holds(p, lastTurn)) { column = p; break; }
    }
    return [...root.querySelectorAll(selector)].find(b => {
      if (!isVisible(b) || b.disabled || (b.getAttribute && b.getAttribute('aria-disabled') === 'true')) return false;
      if (b.closest && b.closest(excluded)) return false;
      if (lastTurn && !holds(lastTurn, b)) {
        if (!holds(column, b) || !(lastTurn.compareDocumentPosition(b) & 4)) return false;
      }
      return isContinue(b);
    }) || null;
  }

  function findErrorScopedRetryButton(doc, adapter, opts) {
    const root = doc || (typeof document !== 'undefined' ? document : null);
    if (!root || typeof root.querySelectorAll !== 'function') return null;
    const o = opts || {};
    const labelRe = o.labelRe || /^(?:retry|try again|reessayer|\u91cd\u8bd5)$/i;
    const errContainerLabelRe = o.errorContainerLabelRe || /^(?:retry|try again|regenerate|reessayer|regenerer|\u91cd\u8bd5)$/i;
    const errContainerSel = o.errorContainerSelector || '[role="alert"], .error-message, .response-error, .ds-message-error, snack-bar-container, [data-testid*="error" i], [class*="error-banner" i], [class*="error-message" i], [class*="message-error" i]';
    const excludedTurnSel = o.excludedTurnSelector || '';
    const isAsciiBtnMatch = (btn, re) => {
      if (!btn || (btn.closest && btn.closest('#rebound-autocontinue-host'))) return false;
      if (!isVisible(btn) || btn.disabled || (btn.getAttribute && btn.getAttribute('aria-disabled') === 'true')) return false;
      const lbl = cleanButtonLabel(btn);
      const ascii = lbl.normalize ? lbl.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : lbl;
      return re.test(ascii);
    };
    const modelTurns = adapter && typeof adapter.findModelTurns === 'function' ? adapter.findModelTurns(root) : [];
    const lastTurn = modelTurns.length ? modelTurns[modelTurns.length - 1] : null;
    const isInsideEarlierTurn = el => {
      if (!el || modelTurns.length <= 1) return false;
      for (let i = 0; i < modelTurns.length - 1; i++) {
        const t = modelTurns[i];
        if (t && (t === el || (typeof t.contains === 'function' && t.contains(el)))) return true;
      }
      return false;
    };

    // 1. Prefer a Retry button strictly inside the most recent explicit retryable error banner/container.
    const errContainers = [...root.querySelectorAll(errContainerSel)];
    for (let i = errContainers.length - 1; i >= 0; i--) {
      const box = errContainers[i];
      if (!box || (box.closest && box.closest('#rebound-autocontinue-host'))) continue;
      if (excludedTurnSel && box.closest && box.closest(excludedTurnSel)) continue;
      if (isInsideEarlierTurn(box) || !isVisible(box)) continue;
      const boxTxt = String(box.textContent || '').replace(/\s+/g, ' ').trim();
      if (!boxTxt || boxTxt.length > 360 || (!isRetryableErrorText(boxTxt) && !parseFrequencyThrottle(boxTxt))) continue;
      const btns = typeof box.querySelectorAll === 'function'
        ? [...box.querySelectorAll('button, [role="button"]')]
        : [];
      for (let j = btns.length - 1; j >= 0; j--) {
        const b = btns[j];
        if (isInsideEarlierTurn(b)) continue;
        if (isAsciiBtnMatch(b, errContainerLabelRe)) return b;
      }
    }

    // 2. Fallback: ONLY when an active retryable error or frequency-throttle notice is detected elsewhere on the page,
    // allow a Retry button strictly inside the LAST model turn (never an earlier message).
    const activeErr = adapter && typeof adapter.detectErrorText === 'function'
      ? String(adapter.detectErrorText(root) || '').trim()
      : '';
    const activeRl = adapter && typeof adapter.detectRateLimit === 'function'
      ? adapter.detectRateLimit(root)
      : null;
    const hasFreqRl = Boolean(activeRl && activeRl.isFrequencyThrottle);
    if ((!activeErr || !isRetryableErrorText(activeErr)) && !hasFreqRl) {
      return null;
    }
    if (!lastTurn || typeof lastTurn.querySelectorAll !== 'function') {
      return null;
    }
    const turnBtns = [...lastTurn.querySelectorAll('button, [role="button"]')];
    for (let j = turnBtns.length - 1; j >= 0; j--) {
      if (isAsciiBtnMatch(turnBtns[j], labelRe)) return turnBtns[j];
    }
    return null;
  }

  /**
   * Pure state classifier for any supported AI web UI turn snapshot.
   * snapshot = {
   *   isGenerating: boolean,
   *   hasContinueButton: boolean,
   *   hasRetryButton: boolean,
   *   errorText: string,
   *   lastTurnText: string,
   * }
   * history = {
   *   previousTexts: string[],
   *   consecutiveCount: number,
   *   consecutiveRetries: number,
   *   maxConsecutive: number,
   *   maxRetries: number,
   * }
   */
  function classifyTurnState(snapshot, history) {
    const snap = snapshot || {};
    const hist = history || {};
    const maxConsecutive = normalizeTurnCap(hist.maxConsecutive, DEFAULT_CONFIG.maxConsecutive);
    const maxRetries = Number(hist.maxRetries != null ? hist.maxRetries : DEFAULT_CONFIG.maxRetries);
    const maxAutoAllows = Number(hist.maxAutoAllows != null ? hist.maxAutoAllows : DEFAULT_CONFIG.maxAutoAllows);
    const count = Number(hist.consecutiveCount || 0);
    const retries = Number(hist.consecutiveRetries || 0);
    const allowCount = Number(hist.allowCount || 0);

    // Tool permission prompts ("Allow" / "Autoriser") often appear MID-TURN while isGenerating is still true.
    if (snap.hasAllowButton && hist.autoAllow !== false) {
      if (allowCount >= maxAutoAllows) {
        return { state: 'allow_limit', action: 'stop', reason: `max_auto_allows_reached (${maxAutoAllows})` };
      }
      return { state: 'needs_allow_button', action: 'click_allow', reason: 'allow_button_visible' };
    }

    if (snap.isGenerating) {
      return { state: 'generating', action: 'wait', reason: 'model_streaming' };
    }

    // Voluntary user stop always takes precedence over retry/continue heuristics.
    if (
      snap.userStopped ||
      isManualStopBannerText(snap.errorText) ||
      isManualStopBannerText(snap.lastTurnText)
    ) {
      return { state: 'user_stopped', action: 'stop', reason: 'user_stopped_generation' };
    }

    // Critical Account Shield hard-stop: suspension / policy violation / CAPTCHA / unusual activity.
    // Must NEVER retry or continue automatically.
    const criticalRisk = (snap.accountRisk && snap.accountRisk.critical)
      ? snap.accountRisk
      : parseAccountRiskBanner(snap.errorText, hist.nowMs);
    if (criticalRisk && criticalRisk.critical) {
      return {
        state: 'account_risk',
        action: 'stop',
        critical: true,
        riskKind: String(criticalRisk.kind || 'account_suspended'),
        lockedUntilMs: Number(criticalRisk.lockedUntilMs || 0),
        untilLabel: String(criticalRisk.untilLabel || ''),
        rawText: String(criticalRisk.rawText || ''),
        reason: String(criticalRisk.reason || criticalRisk.kind || 'account_risk'),
      };
    }

    // Never fire a retry or auto-continue while the latest user turn has not yet received a model response,
    // UNLESS a rate-limit, frequency-throttle notice, or post-throttle recovery is active.
    const earlyFreqThrottle = (snap.rateLimit && snap.rateLimit.isFrequencyThrottle)
      ? snap.rateLimit
      : (parseFrequencyThrottle(snap.errorText, { streak: hist.freqThrottleStreak, nowMs: hist.nowMs })
        || parseTurnFrequencyThrottle(snap.lastTurnText, { streak: hist.freqThrottleStreak, nowMs: hist.nowMs }));
    if (snap.pendingUserTurn && !(snap.rateLimit && snap.rateLimit.limited) && !earlyFreqThrottle && !hist.freqThrottleCooldownElapsed) {
      return { state: 'awaiting_response', action: 'wait', reason: 'awaiting_model_response' };
    }

    if (isMcpConnectingText(snap.lastTurnText) && !snap.hasRetryButton && !isRetryableErrorText(snap.errorText)) {
      return { state: 'mcp_connecting', action: 'wait', reason: 'mcp_tool_connecting' };
    }

    const text = String(snap.lastTurnText || '').trim();
    const explicitAskEarly = hasExplicitAskTag(text);
    const explicitDoneEarly =
      hasExplicitDoneTag(text) ||
      (hasExplicitCompletionCue(text) &&
        !hasExplicitContinueCue(text) &&
        !hasUnclosedCodeFence(text) &&
        !hasOpenChecklistItems(text) &&
        !parseWaitDirective(text));
    // Never hijack or overwrite an unsent user attachment (image/screenshot/file) or user text/voice draft
    // staged in the chat composer, even after typing pauses or while a background MCP job/call runs.
    if (snap.isDictating) {
      return { state: 'composer_draft', action: 'wait', reason: 'user_dictating' };
    }
    if (snap.hasUserAttachment && !explicitAskEarly && !explicitDoneEarly) {
      return { state: 'composer_attachment', action: 'wait', reason: 'user_attachment_in_composer' };
    }
    if (snap.hasUserDraft && !explicitAskEarly && !explicitDoneEarly) {
      return {
        state: 'composer_draft',
        action: 'wait',
        reason: snap.isTypingDraft ? 'user_typing_draft' : 'user_draft_in_composer',
      };
    }

    // Server ground truth (live MCP jobs, active tool calls, pending access approvals, plan_manage state)
    const gt = snap.groundTruth && Number(snap.groundTruth.connectedServers || 0) > 0 ? snap.groundTruth : null;
    let mcpBusyEscalated = false;
    let mcpBusyReason = '';
    if (gt) {
      const runningJobs = Number(gt.runningJobs || 0);
      const activeCalls = Number(gt.activeCalls || 0);
      if (runningJobs > 0 || activeCalls > 0) {
        mcpBusyReason = runningJobs > 0 ? `mcp_jobs_running (${runningJobs})` : `mcp_calls_active (${activeCalls})`;
        const busyElapsedMs = Math.max(0, Number(hist.mcpBusyElapsedMs || 0) || 0);
        const busyFallbackMs = Math.max(5000, Number(hist.mcpBusyFallbackMs || 18000) || 18000);
        if (busyElapsedMs < busyFallbackMs) {
          return {
            state: 'mcp_busy',
            action: 'wait',
            reason: mcpBusyReason,
          };
        }
        mcpBusyEscalated = true;
      }
      const pendingAccess = Number(gt.pendingAccessCount || 0);
      if (pendingAccess > 0) {
        return {
          state: 'done',
          action: 'stop',
          reason: 'mcp_access_pending',
          detail: String(gt.pendingAccessSummary || ''),
        };
      }
    }

    const errText = String(snap.errorText || '').trim();
    const modelDowngrade = (snap.modelDowngrade && snap.modelDowngrade.downgraded)
      ? snap.modelDowngrade
      : parseModelDowngradeBanner(errText);
    const quotaEval = resolveEffectiveUsageQuota(
      snap,
      {
        autoWrapUpEnabled: hist.autoWrapUpEnabled !== false,
        autoWrapUpPct: hist.autoWrapUpPct != null ? hist.autoWrapUpPct : DEFAULT_CONFIG.autoWrapUpPct,
        maxConsecutive,
      },
      count + 1
    );
    const sessionWrapUpSent = Boolean(hist.sessionWrapUpSent);
    const justEnabled = Boolean(hist.justEnabled);
    const rateLimitCleared = Boolean(hist.rateLimitCleared);
    const rateLimit = (snap.rateLimit && snap.rateLimit.limited)
      ? snap.rateLimit
      : parseRateLimitBanner(errText, hist.nowMs);
    const gateRateLimit = decision => {
      if (!rateLimit || !rateLimit.limited || !decision) return decision;
      if (decision.action === 'stop' || decision.action === 'wait' || decision.action === 'extract_media') {
        return decision;
      }
      let waitSec = Number(rateLimit.waitSeconds || 0);
      let resetAtMs = Number(rateLimit.resetAtMs || 0);
      let resetLabel = String(rateLimit.resetLabel || '');
      // Fallback to live Gemini 5h reset timestamp when the DOM rate-limit banner omits or truncates the clock time.
      if (waitSec <= 0 && snap.usageQuota && snap.usageQuota.resetTime5h) {
        const rawReset = Number(snap.usageQuota.resetTime5h);
        if (Number.isFinite(rawReset) && rawReset > 0) {
          const now = Number.isFinite(hist.nowMs) ? Number(hist.nowMs) : Date.now();
          const targetMs = rawReset > 1e12 ? rawReset : rawReset * 1000;
          const diffSec = Math.ceil((targetMs - now) / 1000);
          if (diffSec > 0 && diffSec <= 86400) {
            waitSec = Math.max(15, Math.min(86400, diffSec + 15));
            resetAtMs = now + waitSec * 1000;
            const d = new Date(targetMs);
            resetLabel = `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
          }
        }
      }
      if (waitSec > 0) {
        return {
          state: 'rate_limit',
          action: 'wait_rate_limit',
          reason: resetLabel ? `rate_limit_reset (${resetLabel})` : `rate_limit_wait (${waitSec}s)`,
          delaySec: waitSec,
          resetAtMs,
          resetLabel,
        };
      }
      return { state: 'rate_limit', action: 'stop', reason: 'rate_limit_reached' };
    };
    const gateQuotaWrapUp = decision => {
      if (!decision) return decision;
      const isAutomatedContinue =
        decision.action === 'send_prompt' ||
        decision.action === 'click_continue' ||
        decision.action === 'click_confirm' ||
        decision.action === 'attach_and_send' ||
        decision.action === 'send_retry' ||
        decision.action === 'click_retry' ||
        (decision.action === 'extract_media' && !decision.doneAfter);
      if (!isAutomatedContinue) return decision;
      if (modelDowngrade && modelDowngrade.downgraded) {
        return {
          state: 'model_downgraded',
          action: 'stop',
          reason: modelDowngrade.reason || 'model_downgraded',
        };
      }
      if (sessionWrapUpSent) {
        return {
          state: 'wrap_up_done',
          action: 'stop',
          reason: 'auto_wrap_up_completed',
        };
      }
      if (quotaEval.exhausted) {
        return {
          state: 'quota_exhausted',
          action: 'stop',
          reason: `quota_exhausted (${quotaEval.source}=${quotaEval.pct}% >= 98%)`,
        };
      }
      if (quotaEval.triggered && quotaEval.isLiveQuota) {
        return {
          state: 'needs_wrap_up',
          action: 'send_prompt',
          reason: `quota_wrap_up (${quotaEval.source}=${quotaEval.pct}% >= ${quotaEval.threshold}%)`,
          isWrapUp: true,
          quotaEval,
        };
      }
      if (quotaEval.triggered && decision.action === 'send_prompt') {
        return Object.assign({}, decision, { isWrapUp: true, quotaEval });
      }
      // The last allowed turn is the closing, whatever the page offers: after it Auto stops.
      if (maxConsecutive > 0 && count + 1 >= maxConsecutive && ['click_continue', 'click_confirm', 'attach_and_send'].includes(decision.action)) {
        return { state: 'needs_wrap_up', action: 'send_prompt', reason: `closing_last_turn (${count + 1}/${maxConsecutive})`, isWrapUp: true, quotaEval };
      }
      return decision;
    };

    if (modelDowngrade && modelDowngrade.downgraded) {
      return {
        state: 'model_downgraded',
        action: 'stop',
        reason: modelDowngrade.reason || 'model_downgraded',
      };
    }

    // Frequency / anti-flood throttle ("Messages trop frequentes. Veuillez reessayer plus tard.", etc.)
    // takes priority over transient retry and stagnation so we cool down progressively instead of spamming or hard-stopping.
    const rawFreqThrottle = earlyFreqThrottle || (rateLimit && rateLimit.isFrequencyThrottle ? rateLimit : null);
    if ((rawFreqThrottle && rawFreqThrottle.throttled) || hist.freqThrottleCooldownElapsed) {
      const freqStreak = Math.max(0, Number(hist.freqThrottleStreak || 0) || 0);
      if (hist.freqThrottleCooldownElapsed) {
        return gateQuotaWrapUp({
          state: 'transient_error',
          action: snap.hasRetryButton ? 'click_retry' : 'send_retry',
          isThrottleRecovery: true,
          reason: `frequency_throttle_recovery (#${Math.max(1, freqStreak)})`,
        });
      }
      if (freqStreak >= 5) {
        return { state: 'rate_limit', action: 'stop', reason: 'frequency_throttle_limit (5)' };
      }
      const scaledFreq = (rawFreqThrottle && rawFreqThrottle.rawText && Number(rawFreqThrottle.streak || 0) !== freqStreak)
        ? (parseFrequencyThrottle(rawFreqThrottle.rawText, { streak: freqStreak, nowMs: hist.nowMs }) || rawFreqThrottle)
        : rawFreqThrottle;
      return {
        state: 'rate_limit',
        action: 'wait_rate_limit',
        isFrequencyThrottle: true,
        delaySec: Number((scaledFreq && scaledFreq.waitSeconds) || 25),
        resetAtMs: Number((scaledFreq && scaledFreq.resetAtMs) || 0),
        resetLabel: '',
        reason: (scaledFreq && scaledFreq.reason) || `frequency_throttle (${Number((scaledFreq && scaledFreq.waitSeconds) || 25)}s, #${freqStreak + 1})`,
      };
    }

    if (isRetryableErrorText(errText)) {
      if (rateLimit && rateLimit.limited) {
        return gateRateLimit({ state: 'transient_error', action: 'send_retry', reason: 'rate_limit' });
      }
      if (retries >= maxRetries) {
        return { state: 'error_limit', action: 'stop', reason: `max_retries_reached (${maxRetries})` };
      }
      return gateQuotaWrapUp({
        state: 'transient_error',
        action: snap.hasRetryButton ? 'click_retry' : 'send_retry',
        reason: errText ? errText.slice(0, 80) : 'transient_error',
      });
    }

    if (maxConsecutive > 0 && count >= maxConsecutive) {
      return { state: 'limit_reached', action: 'stop', reason: `max_consecutive_reached (${maxConsecutive})` };
    }

    if (!text && !snap.hasContinueButton) {
      if (rateLimit && rateLimit.limited) {
        return gateRateLimit({ state: 'needs_continue_prompt', action: 'send_prompt', reason: 'rate_limit' });
      }
      return { state: 'idle', action: 'wait', reason: 'no_turn_text' };
    }

    if ((justEnabled || rateLimitCleared) && quotaEval.triggered && !sessionWrapUpSent) {
      const wrapReason = `${rateLimitCleared ? 'quota_wrap_up_after_rate_limit' : 'quota_wrap_up_on_enable'} (${quotaEval.source}=${quotaEval.pct}% >= ${quotaEval.threshold}%)`;
      if (rateLimit && rateLimit.limited) {
        return gateRateLimit({ state: 'needs_wrap_up', action: 'send_prompt', reason: wrapReason, isWrapUp: true, quotaEval });
      }
      // When the user explicitly enables Auto (or clears a rate-limit banner, e.g. by switching models)
      // on a tab already at >=threshold (even 98%-100%), honor their intent by sending the 1-shot wrap-up prompt
      // instead of silently turning OFF; sessionWrapUpSent then locks Auto OFF after the wrap-up reply.
      return { state: 'needs_wrap_up', action: 'send_prompt', reason: wrapReason, isWrapUp: true, quotaEval };
    }

    const withDelay = decision => {
      if (!decision || (decision.action !== 'send_prompt' && decision.action !== 'click_continue' && decision.action !== 'click_confirm' && decision.action !== 'attach_and_send')) {
        return decision;
      }
      if (rateLimit && rateLimit.limited) {
        return gateRateLimit(decision);
      }
      const gated = gateQuotaWrapUp(decision);
      if (!gated || gated.action === 'stop' || gated.isWrapUp) {
        return gated;
      }
      const minDelaySec = Math.max(
        0,
        Math.min(300, Math.max(Number(hist.minDelaySec || 0) || 0, Number(hist.adaptiveMinGapSec || 0) || 0))
      );
      const asyncCue = detectAsyncProcessWaitCue(text, {
        defaultSec: hist.asyncWaitDefaultSec,
        maxSec: hist.maxAsyncWaitSec,
        streak: hist.asyncWaitStreak,
        backoffEnabled: hist.backoffEnabled,
      });
      let asyncSec = asyncCue ? asyncCue.waitSeconds : 0;
      let asyncReason = asyncCue ? asyncCue.reason : '';
      if (mcpBusyEscalated && (!asyncCue || asyncCue.source !== 'protocol_tag')) {
        const defaultSec = Math.max(5, Math.min(300, Number(hist.asyncWaitDefaultSec || DEFAULT_CONFIG.asyncWaitDefaultSec) || 20));
        const maxSec = Math.max(defaultSec, Math.min(600, Number(hist.maxAsyncWaitSec || DEFAULT_CONFIG.maxAsyncWaitSec) || 300));
        const streak = Math.max(0, Number(hist.asyncWaitStreak || 0) || 0);
        const mults = [1, 1.5, 2.25, 3, 4];
        const mult = hist.backoffEnabled !== false ? mults[Math.min(streak, mults.length - 1)] : 1;
        const busyWaitSec = Math.max(5, Math.min(maxSec, Math.round(defaultSec * mult)));
        if (busyWaitSec > asyncSec) {
          asyncSec = busyWaitSec;
          asyncReason = `mcp_busy_wait (${busyWaitSec}s, ${mcpBusyReason})`;
        }
      }
      const delaySec = Math.max(minDelaySec, asyncSec);
      if (delaySec <= 0) return gated;
      return Object.assign({}, gated, {
        delaySec,
        delayReason: asyncSec >= minDelaySec && asyncReason ? asyncReason : `min_delay (${minDelaySec}s)`,
        isAsyncWait: Boolean(asyncCue || mcpBusyEscalated),
      });
    };

    const waitDirective = parseWaitDirective(text);
    const asyncCueEarly = !waitDirective
      ? detectAsyncProcessWaitCue(text, {
          defaultSec: hist.asyncWaitDefaultSec,
          maxSec: hist.maxAsyncWaitSec,
          streak: hist.asyncWaitStreak,
          backoffEnabled: hist.backoffEnabled,
        })
      : null;
    const isWaitingTurn = Boolean(waitDirective || mcpBusyEscalated || asyncCueEarly);
    const stag = isWaitingTurn ? { stagnated: false, reason: '' } : detectStagnation(text, hist.previousTexts);
    if (stag.stagnated) {
      return { state: 'stagnated', action: 'stop', reason: stag.reason };
    }

    if (snap.hasContinueButton) {
      return withDelay({ state: 'needs_continue_button', action: 'click_continue', reason: 'continue_button_visible' });
    }

    const explicitAskTag = hasExplicitAskTag(text);
    const explicitDoneTag = hasExplicitDoneTag(text);
    const explicitContinue = hasExplicitContinueCue(text);
    const unclosedFence = hasUnclosedCodeFence(text);
    const openChecklist = hasOpenChecklistItems(text);
    const explicitDone = hasExplicitCompletionCue(text);
    const continueMode = String(hist.continueMode || DEFAULT_CONFIG.continueMode).toLowerCase();
    const attachDir = hist.autoAttach !== false && !hist.alreadyAttachedTurn ? parseAttachDirectives(text) : null;
    const extractDir = hist.autoExtract !== false && !hist.alreadyExtractedTurn ? parseExtractDirectives(text) : null;
    const queuedAttach = hist.autoAttach !== false && !hist.alreadyAttachedTurn
      ? collectPendingAttachments(gt, hist.consumedAttachmentIds)
      : { projectPaths: [], capturePaths: [], ids: [], labels: [] };

    // Deterministic protocol tags always take precedence over heuristic continue cues & confirm buttons.
    // Exception: if the model suddenly claims there is no prior context / active task ("amnesia")
    // despite earlier turns in this conversation, attempt ONE single-shot context recovery before stopping.
    const isAmnesiaReply = isContextAmnesiaReply(text);
    const hasPriorContext = Boolean(
      hist.hasPriorContext ||
      Number(snap.turnCount || 0) >= 2 ||
      (Array.isArray(hist.previousTexts) && hist.previousTexts.some(t => t && !isContextAmnesiaReply(t)))
    );
    const amnesiaRecoveries = Number(hist.amnesiaRecoveryCount || 0);
    if (isAmnesiaReply && hasPriorContext && amnesiaRecoveries < 1) {
      return withDelay({
        state: 'needs_context_recovery',
        action: 'send_prompt',
        reason: 'context_amnesia_recovery',
        isContextRecovery: true,
      });
    }
    if (explicitAskTag) {
      return { state: 'done', action: 'stop', reason: 'needs_user_input' };
    }
    if (extractDir) {
      const doneAfter = Boolean(
        (explicitDoneTag && !unclosedFence && !waitDirective && !attachDir) ||
        (explicitDone && !explicitContinue && !unclosedFence && !openChecklist && !waitDirective && !attachDir)
      );
      return gateQuotaWrapUp({
        state: 'needs_extract',
        action: 'extract_media',
        reason: 'protocol_extract',
        extractDir,
        doneAfter,
      });
    }
    const hasAutoAttachWork = Boolean(
      attachDir ||
      (queuedAttach.ids.length > 0 && !explicitDoneTag)
    );
    if (hasAutoAttachWork) {
      const mergedPaths = [];
      const seenP = new Set();
      for (const p of [...(attachDir ? attachDir.paths : []), ...queuedAttach.projectPaths]) {
        const k = p.toLowerCase();
        if (!seenP.has(k) && mergedPaths.length < 6) {
          seenP.add(k);
          mergedPaths.push(p);
        }
      }
      const capturePaths = queuedAttach.capturePaths.slice(0, Math.max(0, 6 - mergedPaths.length));
      const includeLatestStudioMedia = Boolean(attachDir && attachDir.includeLatestStudioMedia);
      const attachLabels = [
        ...mergedPaths,
        ...capturePaths,
        ...(includeLatestStudioMedia ? ['latest Studio capture'] : []),
      ];
      return withDelay({
        state: 'needs_attach',
        action: 'attach_and_send',
        reason: attachDir ? 'protocol_attach' : 'mcp_auto_attach',
        attachPaths: mergedPaths,
        capturePaths,
        includeLatestStudioMedia,
        attachmentIds: queuedAttach.ids,
        attachLabels,
      });
    }
    if (explicitDoneTag && !unclosedFence && !waitDirective) {
      return { state: 'done', action: 'stop', reason: 'explicit_completion' };
    }
    if (explicitDone && !explicitContinue && !unclosedFence && !openChecklist && !waitDirective) {
      return { state: 'done', action: 'stop', reason: 'explicit_completion' };
    }

    if (snap.hasConfirmButton) {
      return withDelay({ state: 'needs_confirm_button', action: 'click_confirm', reason: 'confirm_button_visible' });
    }

    if (waitDirective) {
      return withDelay({ state: 'needs_continue_prompt', action: 'send_prompt', reason: waitDirective.reason });
    }

    if (unclosedFence) {
      return withDelay({ state: 'needs_continue_prompt', action: 'send_prompt', reason: 'unclosed_code_fence' });
    }
    if (explicitContinue) {
      return withDelay({ state: 'needs_continue_prompt', action: 'send_prompt', reason: 'explicit_continue_cue' });
    }
    if (openChecklist) {
      return withDelay({ state: 'needs_continue_prompt', action: 'send_prompt', reason: 'open_checklist_items' });
    }

    if (hasBlockingUserQuestion(text)) {
      return { state: 'done', action: 'stop', reason: 'needs_user_input' };
    }

    if (gt && gt.hasPlan && isPlanRelevantToSession(gt, {
      sessionActivitySinceMs: hist.sessionActivitySinceMs,
      chatTitle: snap.chatTitle || hist.chatTitle || '',
      nowMs: hist.nowMs,
    })) {
      const totalSteps = Number(gt.totalSteps || 0);
      const remainingSteps = Number(gt.remainingSteps || 0);
      const blockedSteps = Number(gt.blockedSteps || 0);
      if (remainingSteps > 0) {
        if (blockedSteps > 0 && remainingSteps === blockedSteps) {
          return { state: 'done', action: 'stop', reason: 'mcp_plan_blocked' };
        }
        return withDelay({
          state: 'needs_continue_prompt',
          action: 'send_prompt',
          reason: 'mcp_plan_remaining',
          nextStepTitle: String(gt.nextStepTitle || ''),
        });
      }
      if (totalSteps > 0 && remainingSteps === 0) {
        return { state: 'done', action: 'stop', reason: 'mcp_plan_complete' };
      }
    }

    if (continueMode !== 'cues_only') {
      return withDelay({ state: 'needs_continue_prompt', action: 'send_prompt', reason: 'until_done_active' });
    }

    return { state: 'done', action: 'stop', reason: 'completed_turn' };
  }

  function normalizeMatchToken(s) {
    const raw = String(s || '').trim();
    if (!raw) return '';
    const ascii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
    return ascii.toLowerCase().replace(/[^a-z0-9/_-]+/g, ' ').replace(/\s+/g, ' ').trim();
  }

  function escapeRegexLiteral(s) {
    return String(s || '').replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  }

  const TITLE_STOPWORDS = new Set([
    'the', 'and', 'for', 'with', 'from', 'into', 'this', 'that', 'your', 'our', 'new', 'chat',
    'les', 'des', 'une', 'sur', 'dans', 'avec', 'pour', 'par', 'mon', 'mes', 'ton', 'tes', 'son', 'ses', 'aux', 'est', 'sont', 'pas',
    // Generic workflow/project words that caused false cross-project matches (e.g. "Strike of Trois V5 Audit" matching "Audit & evolution video-of-trois")
    'audit', 'reprise', 'fix', 'debug', 'test', 'tests', 'plan', 'prep', 'etape', 'etapes', 'phase', 'suite',
    'update', 'mise', 'jour', 'point', 'etat', 'refonte', 'cadrage', 'prompt', 'prompts', 'session', 'mode',
    'auto', 'mcp', 'rebound', 'projet', 'projets', 'chantier', 'check', 'review', 'sync', 'build', 'release',
  ]);

  function extractTitleTokens(s) {
    return normalizeMatchToken(s)
      .split(/[^a-z0-9]+/)
      .filter(t => t.length >= 3 && !/^v\d+$/.test(t) && !TITLE_STOPWORDS.has(t));
  }

  function titleMatchScore(a, b) {
    const na = normalizeMatchToken(a);
    const nb = normalizeMatchToken(b);
    if (!na || !nb || na.length < 4 || nb.length < 4) return 0;
    if (na === nb) return 100;
    if (na.length >= 6 && nb.length >= 6 && (na.includes(nb) || nb.includes(na))) return 80;
    const ta = Array.from(new Set(extractTitleTokens(na)));
    const tb = Array.from(new Set(extractTitleTokens(nb)));
    const minLen = Math.min(ta.length, tb.length);
    if (minLen < 2) return 0;
    const setB = new Set(tb);
    let shared = 0;
    for (const t of ta) {
      if (setB.has(t)) shared += 1;
    }
    const union = ta.length + tb.length - shared;
    const jaccard = union > 0 ? shared / union : 0;
    if (shared >= 2 && shared / minLen >= 0.5 && jaccard >= 0.45) return 70;
    return 0;
  }

  function extractExplicitConnectorNames(connectorHints) {
    const raw = String(connectorHints || '');
    if (!raw) return [];
    const out = [];
    const seen = new Set();
    const re = /(?:@Rebound[- ]Mcp\/|Connecting to Rebound Mcp\/|\bRebound Mcp\/)([A-Za-z0-9_.-]+)/gi;
    let m;
    while ((m = re.exec(raw)) !== null) {
      const clean = String(m[1] || '').replace(/\.+$/, '').trim();
      const norm = normalizeMatchToken(clean);
      if (norm && !seen.has(norm)) {
        seen.add(norm);
        out.push(clean);
      }
    }
    return out;
  }

  function serverMatchesConnectorName(serverName, connectorName) {
    const s = normalizeMatchToken(serverName);
    const c = normalizeMatchToken(connectorName);
    if (!s || !c) return false;
    if (s === c) return true;
    // Known alias: legacy connector name "easy-mcp" serves the "rebound-mcp" folder
    if ((s === 'rebound-mcp' && c === 'easy-mcp') || (s === 'easy-mcp' && c === 'rebound-mcp')) return true;
    return false;
  }

  function isPlanRelevantToSession(gt, ctx) {
    if (!gt || gt.scopeMatched === false || !gt.hasPlan) return false;
    const c = ctx || {};
    const chatTitle = String(c.chatTitle || gt.matchedSessionTitle || '').trim();
    const planTitle = String(gt.planSessionTitle || '').trim();
    const planGoal = String(gt.planGoal || '').trim();
    const matchedSid = String(gt.matchedSessionId || '').trim();
    const planSid = String(gt.planSessionId || '').trim();

    const sameSid = Boolean(matchedSid && planSid && matchedSid === planSid);
    const titleScore = chatTitle && planTitle ? titleMatchScore(chatTitle, planTitle) : 0;
    const goalScore = chatTitle && planGoal ? titleMatchScore(chatTitle, planGoal) : 0;
    const titleMatches = titleScore > 0 || goalScore > 0;

    if (!sameSid && chatTitle && planTitle && normalizeMatchToken(chatTitle).length >= 4 && normalizeMatchToken(planTitle).length >= 4 && !titleMatches) {
      return false;
    }
    if (matchedSid && planSid && !sameSid && !titleMatches) {
      return false;
    }

    const remainingSteps = Number(gt.remainingSteps || 0);
    const planUpdatedAtMs = Number(gt.planUpdatedAtMs || 0);
    const activitySinceMs = Number(c.sessionActivitySinceMs || 0);
    const nowRefMs = Number.isFinite(c.nowMs) ? Number(c.nowMs) : Date.now();
    if (planUpdatedAtMs > 0) {
      const olderThanSession = activitySinceMs > 0 && planUpdatedAtMs < activitySinceMs;
      const olderThan15m = activitySinceMs <= 0 && (nowRefMs - planUpdatedAtMs > 15 * 60 * 1000);
      if (remainingSteps === 0) {
        if (olderThanSession || olderThan15m) return false;
      } else if (olderThanSession || olderThan15m) {
        const recentlyUpdated = (nowRefMs - planUpdatedAtMs) <= 30 * 60 * 1000;
        if (!((sameSid || titleMatches) && recentlyUpdated)) {
          return false;
        }
      }
    }
    return true;
  }

  function hasProjectNameMention(haystack, projectName) {
    const h = normalizeMatchToken(haystack);
    const n = normalizeMatchToken(projectName);
    if (!h || !n || n.length < 3) return false;
    const re = new RegExp(`(?:^|[^a-z0-9])${escapeRegexLiteral(n)}(?:$|[^a-z0-9])`, 'i');
    return re.test(h);
  }

  /**
   * Strictly scopes MCP groundTruth to the current conversation/tab so a plan, job, or access
   * request from project A NEVER leaks into an unrelated chat (e.g. project B or non-MCP chat).
   */
  function resolveScopedGroundTruth(rawGt, context) {
    if (!rawGt || typeof rawGt !== 'object') return null;
    const ctx = context || {};
    const scopeSel = String(ctx.projectScope || 'auto').trim();
    const servers = Array.isArray(rawGt.servers) ? rawGt.servers : null;
    const projects = Array.isArray(rawGt.projects) ? rawGt.projects : [];
    const defaultIconDataUrl = rawGt.defaultIconDataUrl || '';

    const makeNeutral = (scopeMode, availableServers) => ({
      connectedServers: 0,
      availableServers: Number(availableServers || 0),
      scopeMode,
      scopeMatched: false,
      matchedProject: '',
      matchedPort: 0,
      matchedSessionId: '',
      matchedSessionTitle: '',
      trustMode: String(rawGt.trustMode || ''),
      runningJobs: 0,
      activeCalls: 0,
      pendingAccessCount: 0,
      pendingAccessSummary: '',
      pendingAttachments: [],
      hasPlan: false,
      totalSteps: 0,
      doneSteps: 0,
      remainingSteps: 0,
      blockedSteps: 0,
      nextStepTitle: '',
      planUpdatedAtMs: 0,
      planSessionId: '',
      planSessionTitle: '',
      planGoal: '',
      projects,
      servers: servers || [],
      defaultIconDataUrl,
    });

    if (scopeSel === 'none') {
      return makeNeutral('none', servers ? servers.length : Number(rawGt.connectedServers || 0));
    }

    // Legacy payloads without per-server breakdown (e.g. direct unit-test fixtures)
    if (!servers) {
      return rawGt;
    }

    if (!servers.length) {
      return makeNeutral('no_servers', 0);
    }

    const wrapMatched = (srv, scopeMode) => {
      const chatTitleRaw = String(ctx.chatTitle || '').trim();
      const srvSessions = Array.isArray(srv.sessions) ? srv.sessions : [];
      let matchedSess = null;
      if (chatTitleRaw && srvSessions.length > 0) {
        const sessScored = srvSessions.map(s => {
          const tScore = titleMatchScore(chatTitleRaw, s.title || '');
          const fScore = s.autoFocus ? Math.round(titleMatchScore(chatTitleRaw, s.autoFocus) * 0.7) : 0;
          return { s, score: Math.max(tScore, fScore) };
        });
        sessScored.sort((a, b) => b.score - a.score);
        if (sessScored[0].score > 0 && (sessScored.length === 1 || sessScored[0].score > sessScored[1].score)) {
          matchedSess = sessScored[0].s;
        }
      }
      const matchedSessionId = matchedSess ? String(matchedSess.id || '') : '';
      const matchedSessionTitle = matchedSess ? String(matchedSess.title || matchedSess.autoFocus || '') : '';

      const planScopes = Array.isArray(srv.planScopes) ? srv.planScopes : [];
      let pickedPlan = null;
      if (planScopes.length > 0 && (matchedSessionId || chatTitleRaw)) {
        const bySid = matchedSessionId
          ? planScopes.find(sc => sc && String(sc.sessionId || '') === matchedSessionId)
          : null;
        if (bySid) {
          pickedPlan = bySid;
        } else if (chatTitleRaw) {
          const byTitle = planScopes
            .map(sc => {
              const s1 = titleMatchScore(chatTitleRaw, (sc && sc.sessionTitle) || '');
              const s2 = titleMatchScore(chatTitleRaw, (sc && sc.goal) || '');
              return { sc, score: Math.max(s1, s2) };
            })
            .sort((a, b) => b.score - a.score);
          if (byTitle[0] && byTitle[0].score > 0) {
            pickedPlan = byTitle[0].sc;
          }
        }
      }

      const effHasPlan = pickedPlan ? true : Boolean(srv.hasPlan);
      const effTotalSteps = pickedPlan ? Number(pickedPlan.totalSteps || 0) : Number(srv.totalSteps || 0);
      const effDoneSteps = pickedPlan ? Number(pickedPlan.doneSteps || 0) : Number(srv.doneSteps || 0);
      const effRemainingSteps = pickedPlan ? Number(pickedPlan.remainingSteps || 0) : Number(srv.remainingSteps || 0);
      const effBlockedSteps = pickedPlan ? Number(pickedPlan.blockedSteps || 0) : Number(srv.blockedSteps || 0);
      const effNextStep = pickedPlan ? String(pickedPlan.nextStepTitle || '') : String(srv.nextStepTitle || '');
      const effPlanUpdatedAtMs = pickedPlan ? Number(pickedPlan.updatedAtMs || 0) : Number(srv.planUpdatedAtMs || 0);
      const effPlanSessionId = pickedPlan ? String(pickedPlan.sessionId || '') : String(srv.planSessionId || '');
      const effPlanSessionTitle = pickedPlan ? String(pickedPlan.sessionTitle || '') : String(srv.planSessionTitle || '');
      const effPlanGoal = pickedPlan ? String(pickedPlan.goal || '') : String(srv.planGoal || '');

      // Strict per-session filtering for pendingAttachments so concurrent tabs/browsers sharing an MCP server
      // NEVER steal each other's queued read_file / screenshot files.
      const rawAtts = Array.isArray(srv.pendingAttachments) ? srv.pendingAttachments : [];
      let scopedAtts = [];
      if (rawAtts.length > 0) {
        if (matchedSessionId) {
          scopedAtts = rawAtts.filter(a => {
            if (!a || typeof a !== 'object') return false;
            const aSid = String(a.sessionId || '').trim();
            if (!aSid) return srvSessions.length <= 1;
            return aSid === matchedSessionId;
          });
        } else if (srvSessions.length > 1) {
          // Multiple concurrent sessions on this server and no unique session matched this tab: refuse to guess.
          scopedAtts = [];
        } else if (srvSessions.length === 1) {
          const onlySess = srvSessions[0] || {};
          const onlyTitle = String(onlySess.title || onlySess.autoFocus || '').trim();
          const normChatTitle = normalizeMatchToken(chatTitleRaw);
          const normOnlyTitle = normalizeMatchToken(onlyTitle);
          const isGenericTabTitle = !normChatTitle || /^(?:gemini|google gemini|new chat|nouvelle discussion|claude|ai studio|google ai studio|chatgpt|deepseek|qwen|qwen chat)$/.test(normChatTitle);
          const titleConflict = Boolean(
            normOnlyTitle.length >= 4 && (
              (normChatTitle.length >= 4 && titleMatchScore(chatTitleRaw, onlyTitle) === 0) ||
              (isGenericTabTitle && rawAtts.some(a => a && String(a.sessionId || '').trim()))
            )
          );
          scopedAtts = titleConflict ? [] : rawAtts;
        } else {
          scopedAtts = rawAtts;
        }
      }

      return {
        connectedServers: 1,
        availableServers: servers.length,
        scopeMode,
        scopeMatched: true,
        matchedProject: String(srv.name || ''),
        matchedPort: Number(srv.port || 0),
        matchedSessionId,
        matchedSessionTitle,
        trustMode: String(srv.trustMode || rawGt.trustMode || ''),
        runningJobs: matchedSess ? Number(matchedSess.runningJobs || 0) : Number(srv.runningJobs || 0),
        activeCalls: matchedSess ? Number(matchedSess.activeCalls || 0) : Number(srv.activeCalls || 0),
        pendingAccessCount: matchedSess ? Number(matchedSess.pendingAccessCount || 0) : Number(srv.pendingAccessCount || 0),
        pendingAccessSummary: matchedSess ? String(matchedSess.pendingAccessSummary || '') : String(srv.pendingAccessSummary || ''),
        pendingAttachments: scopedAtts,
        hasPlan: effHasPlan,
        totalSteps: effTotalSteps,
        doneSteps: effDoneSteps,
        remainingSteps: effRemainingSteps,
        blockedSteps: effBlockedSteps,
        nextStepTitle: effNextStep,
        planUpdatedAtMs: effPlanUpdatedAtMs,
        planSessionId: effPlanSessionId,
        planSessionTitle: effPlanSessionTitle,
        planGoal: effPlanGoal,
        projects,
        servers,
        defaultIconDataUrl,
      };
    };

    // Explicit manual tab binding (selected via project chip in drawer)
    if (scopeSel && scopeSel !== 'auto') {
      const targetLow = scopeSel.toLowerCase();
      const hit = servers.find(s =>
        (s.port && String(s.port) === scopeSel) ||
        (s.folder && String(s.folder).toLowerCase() === targetLow) ||
        (s.name && String(s.name).toLowerCase() === targetLow)
      );
      return hit ? wrapMatched(hit, 'manual') : makeNeutral('manual_missing', servers.length);
    }

    // Strict Auto matching: require an explicit positive signal tying THIS chat to a unique server.
    // Explicit connector veto: if the chat explicitly invokes @Rebound Mcp/<X>, ONLY servers matching
    // one of those connector names are eligible (prevents hijacking an unrelated server like video-of-trois
    // when jeux-mobiles is offline or unattached).
    const explicitConnectors = extractExplicitConnectorNames(ctx.connectorHints || '');
    let candidateServers = servers;
    if (explicitConnectors.length > 0) {
      candidateServers = servers.filter(srv =>
        explicitConnectors.some(cn => serverMatchesConnectorName(srv.name || '', cn))
      );
      if (!candidateServers.length) {
        return makeNeutral('connector_unmatched', servers.length);
      }
    }

    const normTitle = normalizeMatchToken(ctx.chatTitle || '');
    const turnHaystack = `${ctx.chatTitle || ''}\n${ctx.connectorHints || ''}\n${String(ctx.lastTurnText || '').slice(-3500)}`;
    const scored = candidateServers.map(srv => {
      let score = 0;
      const titles = Array.isArray(srv.sessionTitles) ? srv.sessionTitles : [];
      if (normTitle.length >= 4) {
        for (const st of titles) {
          const ts = titleMatchScore(ctx.chatTitle || '', st);
          if (ts > score) score = ts;
        }
      }
      const name = String(srv.name || '').trim();
      if (name && (explicitConnectors.some(cn => serverMatchesConnectorName(name, cn)) || hasProjectNameMention(ctx.connectorHints || '', name))) {
        score = Math.max(score, 90);
      } else if (name && hasProjectNameMention(turnHaystack, name)) {
        score = Math.max(score, 50);
      }
      return { srv, score };
    });

    scored.sort((a, b) => b.score - a.score);
    if (scored[0].score > 0 && (scored.length === 1 || scored[0].score > scored[1].score)) {
      return wrapMatched(scored[0].srv, 'matched');
    }
    return makeNeutral('unmatched', servers.length);
  }

  const HARNESS_COMMAND = '/rebound-harness';

  function buildHarnessCommandPrompt(projectName) {
    const cleanProj = String(projectName || '').trim();
    const scope = cleanProj ? ` for project "${cleanProj}"` : '';
    return `${HARNESS_COMMAND}${scope} — Call use_skill(name="rebound-harness") first: it says who and where you are and which AI tools this user has. Follow it to check and complete how agents start on this project, for these tools only, without duplicating inherited layers or overwriting user rules.`;
  }

  function isContextAmnesiaReply(text) {
    const raw = String(text || '').trim();
    if (!raw || raw.length > 1600) return false;
    const ascii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
    const patterns = [
      /\b(?:aucun|pas\s+de)\s+contexte(?:\s+ni\s+(?:de\s+)?tache)?(?:\s+en\s+cours)?\b/i,
      /\b(?:aucune|pas\s+de)\s+tache\s+en\s+cours\b/i,
      /\b(?:aucun|pas\s+d['\u2019])\s*historique\s+d['\u2019]execution\b/i,
      /\b(?:aucun|pas\s+d['\u2019])\s*historique\b[^.\n]{0,60}\b(?:session|conversation|poursuivre|accessible)\b/i,
      /\bindiquez-moi\s+l['\u2019]objectif\s+initial\b/i,
      /\b(?:no|don['\u2019]t\s+have\s+any|do\s+not\s+have\s+any)\s+(?:prior\s+)?context\b[^.\n]{0,60}\b(?:session|conversation|task|history|continue)\b/i,
      /\bno\s+(?:active|ongoing|current)\s+task\b[^.\n]{0,60}\b(?:session|conversation|history|continue)\b/i,
      /\bno\s+(?:conversation|execution)\s+history\b/i,
      /\bplease\s+(?:provide|share)\s+the\s+initial\s+(?:goal|objective|task)\b/i,
    ];
    return patterns.some(re => re.test(ascii));
  }

  function extractRemainingStepsSummary(text, maxChars) {
    const limit = Math.max(80, Number(maxChars || 220));
    const raw = String(text || '').trim();
    if (!raw || raw.length < 24) return '';
    const tail = raw.slice(-2200);
    const lines = tail.split(/\r?\n/).map(l => l.trim());
    const headingRe = /^(?:#{1,4}\s*|\*{1,2})?(?:reste\s+a\s+(?:executer|faire|traiter|terminer|effectuer)|prochaines?\s+etapes?|etapes?\s+restantes?|suite\s+a\s+(?:executer|faire)|a\s+faire\s+(?:ensuite|des\s+le\s+tour\s+suivant)|remaining(?:\s+steps?|\s+tasks?|\s+work)?|next\s+steps?|left\s+to\s+do|pending\s+steps?)\b/i;
    const cleanLine = line => String(line || '')
      .replace(/^\s*(?:[-*+\u2022]|\d+[.)])\s*/, '')
      .replace(/^\[[ xX]?\]\s*/, '')
      .replace(/\*\*|__|`/g, '')
      .replace(/\s+/g, ' ')
      .trim();
    let startIdx = -1;
    for (let i = lines.length - 1; i >= 0; i -= 1) {
      const ascii = lines[i].normalize ? lines[i].normalize('NFD').replace(/[\u0300-\u036f]/g, '') : lines[i];
      if (headingRe.test(ascii)) {
        startIdx = i + 1;
        break;
      }
    }
    const items = [];
    const isMetaFooter = line => /^\((?:en\s+attente\s+de\s+relance|waiting\s+for\s+(?:auto-?)?continue)/i.test(
      line.normalize ? line.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : line
    );
    if (startIdx >= 0) {
      for (let i = startIdx; i < lines.length && items.length < 4; i += 1) {
        const l = lines[i];
        if (!l) continue;
        if (isMetaFooter(l)) break;
        if (/^#{1,4}\s+/.test(l)) break;
        const c = cleanLine(l);
        if (c.length >= 6) items.push(c);
      }
    } else if (hasExplicitContinueCue(tail)) {
      const numbered = [];
      for (let i = lines.length - 1; i >= 0 && numbered.length < 4; i -= 1) {
        const l = lines[i];
        if (!l || isMetaFooter(l)) continue;
        if (/^\d+[.)]\s+\S/.test(l)) {
          const c = cleanLine(l);
          if (c.length >= 6) numbered.unshift(c);
        } else if (numbered.length > 0) {
          break;
        }
      }
      if (numbered.length >= 2) items.push(...numbered);
    }
    if (!items.length) return '';
    const joined = items.map((it, idx) => `${idx + 1}. ${it}`).join(' ; ');
    if (joined.length <= limit) return joined;
    return joined.slice(0, limit - 3).replace(/[\s,;.:-]+$/, '') + '...';
  }

  function buildContextRecoveryPrompt(snapshot, config, nextIndex) {
    const stepNum = Number(nextIndex || 1);
    const snap = snapshot || {};
    const gt = snap.groundTruth || null;
    const explicitMcps = extractExplicitConnectorNames(snap.connectorHints || (config && config.connectorHints) || '');
    let mcpMention = explicitMcps.length ? ('@Rebound Mcp/' + explicitMcps[0]) : '';
    if (!mcpMention && gt) {
      if (gt.serverName && String(gt.serverName).trim()) mcpMention = '@Rebound Mcp/' + String(gt.serverName).trim();
      else if (Array.isArray(gt.servers) && gt.servers.length === 1 && gt.servers[0] && gt.servers[0].name) {
        mcpMention = '@Rebound Mcp/' + String(gt.servers[0].name).trim();
      }
    }
    const sample = `${snap.lastTurnText || ''}\n${snap.previousSubstantiveReply || ''}\n${snap.initialUserPrompt || ''}`;
    const isFrench = /\b(etapes?|suite|termines?|terminee?s?|verification|fichiers?|continuer|reprendre|contexte|tache|objectif|session|mission|reste)\b/i.test(
      sample.normalize ? sample.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : sample
    );
    const rawMission = String(snap.initialUserPrompt || '')
      .replace(/^You said\s+/i, '')
      .replace(/\s+/g, ' ')
      .trim();
    const missionExcerpt = rawMission.length > 320 ? (rawMission.slice(0, 317).trim() + '...') : rawMission;
    const prevReply = String(snap.previousSubstantiveReply || '').trim();
    const prevSteps = extractRemainingStepsSummary(prevReply, 420);
    const prevFallback = !prevSteps && prevReply
      ? prevReply.replace(/\s+/g, ' ').slice(-420).trim()
      : '';
    const prefix = mcpMention ? `${mcpMention} ` : '';
    const parts = [];
    if (isFrench) {
      parts.push(`${prefix}Reprise avec rappel de contexte (relance auto #${stepNum}) : le contexte existe bien dans cette session, ne redemande pas l'objectif.`);
      if (missionExcerpt) parts.push(`Mission initiale : ${missionExcerpt}`);
      if (prevSteps) parts.push(`\u00c9tapes restantes annonc\u00e9es au tour pr\u00e9c\u00e9dent : ${prevSteps}`);
      else if (prevFallback) parts.push(`Dernier point d'\u00e9tape : ...${prevFallback}`);
      parts.push('Ex\u00e9cute imm\u00e9diatement les \u00e9tapes restantes, puis termine par [REBOUND_DONE] (ou [REBOUND_WAIT:30s] si un processus tourne).');
    } else {
      parts.push(`${prefix}Context recovery resume (auto-continue #${stepNum}): prior session context exists, do not ask for the objective again.`);
      if (missionExcerpt) parts.push(`Initial mission: ${missionExcerpt}`);
      if (prevSteps) parts.push(`Remaining steps from previous turn: ${prevSteps}`);
      else if (prevFallback) parts.push(`Latest checkpoint: ...${prevFallback}`);
      parts.push('Execute the remaining steps immediately, then end with [REBOUND_DONE] (or [REBOUND_WAIT:30s] if a process is running).');
    }
    return parts.join('\n\n');
  }

  function buildContinuationPrompt(snapshot, config, nextIndex) {
    const custom = String((config && config.customPrompt) || '').trim();
    const preset = String((config && config.promptPreset) || DEFAULT_CONFIG.promptPreset).toLowerCase();
    const text = String((snapshot && snapshot.lastTurnText) || '');
    const gt = snapshot && snapshot.groundTruth ? snapshot.groundTruth : null;
    const planRelevant = isPlanRelevantToSession(gt, {
      sessionActivitySinceMs: config && config.sessionActivitySinceMs,
      chatTitle: (snapshot && snapshot.chatTitle) || (config && config.chatTitle) || '',
      nowMs: config && config.nowMs,
    });
    const canUsePlanStep = Boolean(
      planRelevant &&
      Number(gt.remainingSteps || 0) > 0 &&
      gt.nextStepTitle
    );
    const nextStep = canUsePlanStep ? String(gt.nextStepTitle).trim() : '';
    const isFrench = /\b(etapes?|suite|termines?|terminee?s?|verification|verifiee?s?|fichiers?|continuer|reprendre|envoie|prochaine?s?|reponses?|sections?|parties?|tableaux?|resumes?|recapitulatif|validee?s?|corrigee?s?|dossiers?|projets?|voici|taches?|fusion|sauvegarde|restauration|branche|maintenant|ensuite|effectuee?s?|mis\s+a\s+jour|mise\s+a\s+jour)\b/i.test(
      text.normalize ? text.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : text
    );

    // Anti-degradation auto wrap-up ALWAYS takes precedence over customPrompt and unclosed code fences.
    const stepNum = Number(nextIndex || 1);
    const quotaEval = resolveEffectiveUsageQuota(snapshot, config, stepNum);
    const closingReason = String((config && config.closingReason) || '');
    if (quotaEval.triggered || closingReason) {
      const wrapThreshold = quotaEval.threshold;
      const quotaPct = quotaEval.pct;
      const maxCons = quotaEval.maxCons;
      const explicitMcps = extractExplicitConnectorNames((snapshot && snapshot.connectorHints) || (config && config.connectorHints) || '');
      let mcpMention = explicitMcps.length ? ('@Rebound Mcp/' + explicitMcps[0]) : '';
      if (!mcpMention && gt) {
        if (gt.serverName && String(gt.serverName).trim()) mcpMention = '@Rebound Mcp/' + String(gt.serverName).trim();
        else if (Array.isArray(gt.servers) && gt.servers.length === 1 && gt.servers[0] && gt.servers[0].name) mcpMention = '@Rebound Mcp/' + String(gt.servers[0].name).trim();
      }
      // Every closing message goes through these two endings: the next session must not pay for the same mistake twice.
      const lessonsFr = 'note ce que cette session a appris (chaque erreur non triviale corrig\u00e9e : cause, quoi faire, preuve) avec la comp\u00e9tence `learn` si elle existe, sinon dans le fichier de pi\u00e8ges du projet ou AGENTS.md (rien de neuf : dis-le), ';
      const lessonsEn = 'record what this session learned (each non-trivial error fixed: cause, what to do, evidence) with the `learn` skill if available, otherwise in the project pitfalls file or AGENTS.md (nothing new: say so), ';
      const nextPromptFr = lessonsFr + (mcpMention ? ('donne un prompt court et simple pr\u00eat \u00e0 copier-coller pour la prochaine session en mentionnant bien le MCP (' + mcpMention + '), puis termine par [REBOUND_DONE].') : 'donne un prompt court et simple pr\u00eat \u00e0 copier-coller pour la prochaine session en mentionnant bien le MCP (ex. @Rebound Mcp/<projet>), puis termine par [REBOUND_DONE].');
      const nextPromptEn = lessonsEn + (mcpMention ? ('give a short, simple copy-paste prompt for the next session that explicitly mentions the MCP (' + mcpMention + '), then end with [REBOUND_DONE].') : 'give a short, simple copy-paste prompt for the next session that explicitly mentions the MCP (e.g. @Rebound Mcp/<project>), then end with [REBOUND_DONE].');
      if (!quotaEval.triggered) {
        const [whyFr, whyEn] = {
          stagnated: ['tes r\u00e9ponses se r\u00e9p\u00e8tent', 'your answers repeat themselves'],
          error_limit: ['trop d\'erreurs de suite', 'too many errors in a row'],
          model_downgraded: ['le site est pass\u00e9 \u00e0 un mod\u00e8le inf\u00e9rieur', 'the site moved to a lower model'],
        }[closingReason] || ['limite d\'utilisation atteinte', 'usage limit reached'];
        return isFrench
          ? `Cl\u00f4ture auto de session (${whyFr} \u2014 les relances s'arr\u00eatent) : termine proprement l'\u00e9tape en cours sans ouvrir de nouveau chantier, mets \u00e0 jour NEXT_SESSION.md et plan_manage avec l'\u00e9tat exact et les prochaines \u00e9tapes, puis ${nextPromptFr}`
          : `Auto session wrap-up (${whyEn} \u2014 auto-continue stops): cleanly finish or checkpoint the current step without starting new work, update NEXT_SESSION.md and plan_manage with exact remaining steps, then ${nextPromptEn}`;
      }
      if (quotaEval.source === 'claude_banner') {
        return isFrench
          ? `Cl\u00f4ture auto de session (alerte quota Claude ${quotaPct}% >= ${wrapThreshold}% \u2014 ARR\u00caT OBLIGATOIRE / anti-d\u00e9gradation) : n'ouvre aucun nouveau chantier et ne lance aucune \u00e9tape longue ; sauvegarde imm\u00e9diatement l'\u00e9tat exact et les prochaines \u00e9tapes dans NEXT_SESSION.md et plan_manage, puis ${nextPromptFr}`
          : `Auto session wrap-up (Claude usage alert ${quotaPct}% >= ${wrapThreshold}% \u2014 MANDATORY STOP / limit approaching): do not start new work or long steps; immediately checkpoint current state and exact remaining steps in NEXT_SESSION.md and plan_manage, then ${nextPromptEn}`;
      }
      if (quotaEval.source === 'gemini_5h' || quotaEval.source === 'gemini_7d') {
        const winLabelFr = quotaEval.source === 'gemini_7d' ? '7j' : '5h';
        const winLabelEn = quotaEval.source === 'gemini_7d' ? '7d' : '5h';
        return isFrench
          ? `Cl\u00f4ture auto de session (quota Gemini ${winLabelFr} ${quotaPct}% >= ${wrapThreshold}% \u2014 ARR\u00caT OBLIGATOIRE / anti-d\u00e9gradation) : n'ouvre aucun nouveau chantier et ne lance aucune \u00e9tape longue ; sauvegarde imm\u00e9diatement l'\u00e9tat exact et les prochaines \u00e9tapes dans NEXT_SESSION.md et plan_manage, puis ${nextPromptFr}`
          : `Auto session wrap-up (Gemini ${winLabelEn} usage quota ${quotaPct}% >= ${wrapThreshold}% \u2014 MANDATORY STOP / limit approaching): do not start new work or long steps; immediately checkpoint current state and exact remaining steps in NEXT_SESSION.md and plan_manage, then ${nextPromptEn}`;
      }
      const isCtxTriggered = quotaEval.source === 'context';
      return isFrench
        ? (isCtxTriggered
          ? `Cl\u00f4ture auto de session (contexte ${quotaPct}% >= ${wrapThreshold}% \u2014 anti-d\u00e9gradation du mod\u00e8le) : termine proprement l'\u00e9tape en cours sans ouvrir de nouveau chantier, mets \u00e0 jour NEXT_SESSION.md et plan_manage avec l'\u00e9tat exact et les prochaines \u00e9tapes, lance la v\u00e9rification/commit si pr\u00eat, puis ${nextPromptFr}`
          : `Cl\u00f4ture auto de session (limite de relances auto ${stepNum}/${maxCons} \u2014 anti-d\u00e9gradation du mod\u00e8le) : termine proprement l'\u00e9tape en cours sans ouvrir de nouveau chantier, mets \u00e0 jour NEXT_SESSION.md et plan_manage avec l'\u00e9tat exact et les prochaines \u00e9tapes, lance la v\u00e9rification/commit si pr\u00eat, puis ${nextPromptFr}`)
        : (isCtxTriggered
          ? `Auto session wrap-up (${quotaPct}% >= ${wrapThreshold}% context quota \u2014 anti-model-degradation): cleanly finish or checkpoint the current step without starting new work, update NEXT_SESSION.md and plan_manage with exact remaining steps, run verification/commit if ready, then ${nextPromptEn}`
          : `Auto session wrap-up (${quotaPct}% >= ${wrapThreshold}% \u2014 turn ${stepNum}/${maxCons}, anti-model-degradation): cleanly finish or checkpoint the current step without starting new work, update NEXT_SESSION.md and plan_manage with exact remaining steps, run verification/commit if ready, then ${nextPromptEn}`);
    }

    if ((config && config.isContextRecovery) || (snapshot && snapshot.isContextRecovery)) {
      return buildContextRecoveryPrompt(snapshot, config, stepNum);
    }

    if (custom) return custom;

    if (hasUnclosedCodeFence(text)) {
      return isFrench
        ? 'Continue exactement l\u00e0 o\u00f9 tu t\u2019es arr\u00eat\u00e9 pour terminer le bloc et poursuivre les \u00e9tapes restantes. D\u00e8s que tout est fini, termine par [REBOUND_DONE] (ou [REBOUND_ASK] si tu attends un choix humain).'
        : 'Continue right where you left off to finish the truncated block and complete the remaining steps. Once everything is finished, end with [REBOUND_DONE] (or [REBOUND_ASK] if waiting for human input).';
    }
    const inferredSteps = nextStep ? '' : extractRemainingStepsSummary(text, 220);
    const stepHintFr = nextStep
      ? ` Prochaine \u00e9tape : \u00ab ${nextStep} \u00bb.`
      : (inferredSteps ? ` Reste : ${inferredSteps}.` : '');
    const stepHintEn = nextStep
      ? ` Next step: "${nextStep}".`
      : (inferredSteps ? ` Remaining: ${inferredSteps}.` : '');
    const isToolBridgeArmed = Boolean(config && config.toolBridgeArmed);
    const bridgeHintFr = isToolBridgeArmed
      ? ' Outils locaux : \u00e9cris un bloc litt\u00e9ral <rebound_call>```json ... ```</rebound_call> dans la r\u00e9ponse visible puis arr\u00eate-toi.'
      : '';
    const bridgeHintEn = isToolBridgeArmed
      ? ' Local tools: write a literal <rebound_call>```json ... ```</rebound_call> block in your visible reply and stop.'
      : '';
    if (preset === 'dev') {
      return isFrench
        ? `Continue (relance auto #${stepNum}) : termine les \u00e9tapes restantes (tests, v\u00e9rification, commit/livraison si pr\u00e9vu) sans r\u00e9p\u00e9ter le fait.${stepHintFr}${bridgeHintFr} Sinon [REBOUND_WAIT:30s] si un processus tourne, [REBOUND_DONE] une fois fini (\u00e9tat et le\u00e7ons not\u00e9s), ou [REBOUND_ASK] si bloqu\u00e9.`
        : `Continue (auto-continue #${stepNum}): finish remaining steps (tests, verification, commit/release if applicable) without repeating done work.${stepHintEn}${bridgeHintEn} End with [REBOUND_WAIT:30s] if waiting, [REBOUND_DONE] when finished (state and lessons noted), or [REBOUND_ASK] if blocked.`;
    }
    return isFrench
      ? `Continue (relance auto #${stepNum}) : reprends o\u00f9 tu t\u2019es arr\u00eat\u00e9 sans r\u00e9p\u00e9ter le fait.${stepHintFr}${bridgeHintFr} Termine par [REBOUND_WAIT:30s] si une t\u00e2che tourne, [REBOUND_DONE] quand fini, ou [REBOUND_ASK] si bloqu\u00e9.`
      : `Continue (auto-continue #${stepNum}): pick up where you left off without repeating done work.${stepHintEn}${bridgeHintEn} End with [REBOUND_WAIT:30s] if still running, [REBOUND_DONE] when finished, or [REBOUND_ASK] if blocked.`;
  }

  // The whole text of every message Auto writes itself, on lower-case text without accents. A message the user
  // started from one of them has something more or something else: it must never be taken for ours.
  const AUTO_PROMPT_RES = [
    /^continue \((?:relance auto|auto-continue) #\d+\) ?: (?:reprends ou tu t'es arrete|pick up where you left off|termine les etapes restantes \(tests, verification, commit\/livraison si prevu\)|finish remaining steps \(tests, verification, commit\/release if applicable\)) (?:sans repeter le fait|without repeating done work)\.(?: (?:prochaine etape :|reste :|next step:|remaining:|outils locaux :|local tools:) .{0,900}?)? (?:termine par|sinon|end with) \[rebound_wait:30s\] [^[\]]{0,40}\[rebound_done\] [^[\]]{0,60}\[rebound_ask\] (?:si bloque|if blocked)\.$/,
    /^(?:continue exactement la ou tu t'es arrete|continue right where you left off)(?: (?:pour terminer le bloc|to finish the truncated block)(?: (?:et poursuivre les etapes restantes|and complete the remaining steps)\. .{0,45}\[rebound_done\] \([^)]{0,80}\))?)?\.?$/,
    /^(?:cloture auto de session|auto session wrap-up) \([^()]*\) ?: (?:n'ouvre aucun nouveau chantier|termine proprement l'etape en cours|do not start new work|cleanly finish or checkpoint the current step) .*(?:termine par|end with) \[rebound_done\]\.$/,
    /^(?:reprise avec rappel de contexte|context recovery resume) \((?:relance auto|auto-continue) #\d+\) ?: .*\[rebound_wait:30s\] (?:si un processus tourne|if a process is running)\)\.$/,
    /^rebound auto (?:a joint directement dans cette conversation|attached directly to this chat|a extrait et enregistre les medias generes dans le projet|extracted and saved the generated media into the project) ?: (?:\S+\.|.*\[rebound_(?:done|ask)\](?: si tu attends un choix humain\)| if waiting for human input\))?\.)$/,
    /^\[auto-continue (?:actif|active) ?:[^[\]]*(?:\[rebound_[^\]]*\][^[\]]*)*\]$/,
    /^\/rebound-harness(?: for project "[^"]*")? . call use_skill\(name="rebound-harness"\) .*overwriting user rules\.$/,
  ];

  function isSingleStaleAutoContinueChunk(chunk, basePrompt, lastSubmittedPrompt, extraStaleList) {
    const raw = String(chunk || '').trim();
    if (!raw) return true;
    // Strip optional leading @Rebound Mcp/<project> mention prefix before matching known Rebound prompts.
    const stripped = raw.replace(/^(?:@?rebound[\s_-]*mcp\/[^\s]+\s+)+/i, '').trim();
    const candidates = stripped && stripped !== raw ? [raw, stripped] : [raw];
    const comparePool = [basePrompt, lastSubmittedPrompt]
      .concat(Array.isArray(extraStaleList) ? extraStaleList : [])
      .map(s => normalizeForCompare(s))
      .filter(Boolean);
    for (const cand of candidates) {
      const norm = normalizeForCompare(cand);
      if (!norm) return true;
      if (comparePool.includes(norm)) return true;
      const folded = toAsciiLower(cand).replace(/\u2019/g, "'").replace(/\s+/g, ' ');
      if (AUTO_PROMPT_RES.some(re => re.test(folded))) return true;
    }
    return false;
  }

  function isStaleAutoContinueText(draftText, basePrompt, lastSubmittedPrompt, extraStaleList) {
    const draft = String(draftText || '').trim();
    if (!draft) return true;
    if (isSingleStaleAutoContinueChunk(draft, basePrompt, lastSubmittedPrompt, extraStaleList)) return true;
    // If a stale auto-continue prompt was accidentally concatenated twice across lines/paragraphs
    // (single newline on Lexical <p> blocks, double newline, or directly inline),
    // treat it as stale rather than locking Auto-Continue in Draft forever.
    const blocks = draft.split(/\n+/).map(b => b.trim()).filter(Boolean);
    if (blocks.length > 1 && blocks.every(b => isSingleStaleAutoContinueChunk(b, basePrompt, lastSubmittedPrompt, extraStaleList))) {
      return true;
    }
    const inlineParts = draft.split(/(?=(?:Continue\s*\((?:relance auto|auto-continue)\s*#\d+\)|Cl[\u00f4o]ture auto de session|Auto session wrap-up|Continue exactement l[\u00e0a] o[\u00f9u] tu|Continue right where you left off|Rebound Auto (?:a joint|a extrait|attached|extracted)))/i).map(b => b.trim()).filter(Boolean);
    if (inlineParts.length > 1 && inlineParts.every(b => isSingleStaleAutoContinueChunk(b, basePrompt, lastSubmittedPrompt, extraStaleList))) {
      return true;
    }
    return false;
  }

  function mergePromptWithComposerDraft(basePrompt, draftText, lastSubmittedPrompt, extraStaleList) {
    const base = String(basePrompt || '').trim();
    const draft = String(draftText || '').trim();
    if (!draft || isStaleAutoContinueText(draft, base, lastSubmittedPrompt, extraStaleList)) {
      return { text: base, mergedDraft: false, draft: '' };
    }
    if (!base) {
      return { text: draft, mergedDraft: true, draft };
    }
    return { text: `${base}\n\n${draft}`, mergedDraft: true, draft };
  }

  /**
   * Merges a user-authored message (queued draft, idle auto-sent draft, or manual Enter/Send while
   * Auto-Continue is ON) with the continuation prompt / Auto-Continue protocol footer.
   * Keeps the user's message FIRST (preserving leading @mentions and user priority), never merges
   * slash commands, already-tagged messages, or stale auto-continue text.
   */
  function mergeUserMessageWithContinuation(userText, continuationPrompt, opts) {
    const o = opts || {};
    const user = String(userText || '').trim();
    const cont = String(continuationPrompt || '').trim();
    if (!user) return { text: '', merged: false, reason: 'empty' };
    if (/^\/[a-z0-9_-]+/i.test(user)) {
      return { text: user, merged: false, reason: 'slash_command' };
    }
    if (isStaleAutoContinueText(user, cont, o.lastSubmittedPrompt, o.extraStaleList)) {
      return { text: user, merged: false, reason: 'already_continuation' };
    }
    if (
      /\[REBOUND_(?:DONE|ASK|CONTINUE|WAIT(?::[^\]]*)?|ATTACH(?::[^\]]*)?|EXTRACT(?::[^\]]*)?)\]/i.test(user) ||
      /\[Auto-Continue\s+(?:actif|active)\s*:/i.test(user) ||
      /\b(?:relance auto|auto-continue)\s*#\d+/i.test(user)
    ) {
      return { text: user, merged: false, reason: 'already_tagged' };
    }
    if (!o.isTerminalTurn && cont) {
      return { text: `${user}\n\n${cont}`, merged: true, reason: 'merged_continuation' };
    }
    const sample = `${user}\n${String(o.lastTurnText || '')}`;
    const isFrench = typeof o.isFrench === 'boolean'
      ? o.isFrench
      : /\b(etapes?|suite|termines?|terminee?s?|verification|fichiers?|continuer|reprendre|corrige|verifie|ajoute|mets|lance|projet|dossier|tout|merci|aussi|avec|pour|dans|sans|avant|apres|maintenant|ensuite)\b/i.test(
          sample.normalize ? sample.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : sample
        );
    const footer = isFrench
      ? '[Auto-Continue actif : relance auto en cas de plafond d\u2019outils ; termine par [REBOUND_DONE] une fois fini, [REBOUND_WAIT:30s] si en cours, ou [REBOUND_ASK] si bloqu\u00e9.]'
      : '[Auto-Continue active: auto-resumes on tool-call cap; end with [REBOUND_DONE] when finished, [REBOUND_WAIT:30s] if running, or [REBOUND_ASK] if blocked.]';
    return { text: `${user}\n\n${footer}`, merged: true, reason: 'merged_footer' };
  }

  // ---- Site Adapters (extensible: Gemini Web first, ready for Claude / ChatGPT / Le Chat) ----

  const ADAPTERS = new Map();

  function registerAdapter(id, adapter) {
    if (!id || !adapter) return;
    ADAPTERS.set(id, Object.assign({ id }, adapter));
  }

  function getAdapterForHost(hostname) {
    const host = String(hostname || '').toLowerCase();
    for (const adapter of ADAPTERS.values()) {
      if (typeof adapter.matchesHost === 'function' && adapter.matchesHost(host)) {
        return adapter;
      }
    }
    return null;
  }

  function extForMediaMime(mime) {
    const m = String(mime || '').split(';')[0].trim().toLowerCase();
    const map = {
      'image/png': 'png',
      'image/jpeg': 'jpg',
      'image/jpg': 'jpg',
      'image/webp': 'webp',
      'image/gif': 'gif',
      'image/svg+xml': 'svg',
      'audio/wav': 'wav',
      'audio/x-wav': 'wav',
      'audio/mpeg': 'mp3',
      'audio/ogg': 'ogg',
      'video/mp4': 'mp4',
      'video/webm': 'webm',
      'application/pdf': 'pdf',
    };
    return map[m] || 'bin';
  }

  function base64ToFile(item) {
    const mime = String((item && item.mimeType) || 'application/octet-stream');
    const name = String((item && item.filename) || `attachment.${extForMediaMime(mime)}`);
    const bin = atob(String((item && item.data) || ''));
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    return new File([bytes], name, { type: mime });
  }

  function blobToBase64(blob) {
    return new Promise((resolve, reject) => {
      if (typeof FileReader !== 'function') {
        reject(new Error('FileReader unavailable'));
        return;
      }
      const reader = new FileReader();
      reader.onload = () => {
        const res = String(reader.result || '');
        const idx = res.indexOf(',');
        resolve(idx >= 0 ? res.slice(idx + 1) : '');
      };
      reader.onerror = () => reject(reader.error || new Error('FileReader error'));
      reader.readAsDataURL(blob);
    });
  }

  async function extractMediaFromTurnDom(turnEl, opts) {
    if (!turnEl || typeof turnEl.querySelectorAll !== 'function') return [];
    const prefix = String((opts && opts.filenamePrefix) || 'gemini-asset')
      .replace(/[^a-zA-Z0-9_-]+/g, '-')
      .replace(/^-|-$/g, '') || 'gemini-asset';
    const items = [];
    const seenUrls = new Set();
    let seq = 1;

    const pushFromSrc = async (src, fallbackMime, kind, imgEl) => {
      const s = String(src || '').trim();
      if (!s || seenUrls.has(s)) return;
      seenUrls.add(s);
      if (s.startsWith('data:')) {
        const m = s.match(/^data:([^;,]+)(?:;charset=[^;,]+)?;base64,([\s\S]+)$/i);
        if (!m) return;
        const mimeType = m[1].toLowerCase();
        items.push({
          kind,
          mimeType,
          filename: `${prefix}-${seq++}.${extForMediaMime(mimeType)}`,
          data: m[2].replace(/\s+/g, ''),
        });
        return;
      }
      if (typeof fetch === 'function') {
        try {
          const resp = await fetch(s, { credentials: 'include' });
          if (resp.ok) {
            const blob = await resp.blob();
            if (blob && blob.size > 0 && blob.size <= 48 * 1024 * 1024) {
              const mimeType = (blob.type || fallbackMime || 'application/octet-stream').split(';')[0].trim().toLowerCase();
              const data = await blobToBase64(blob);
              if (data) {
                items.push({
                  kind,
                  mimeType,
                  filename: `${prefix}-${seq++}.${extForMediaMime(mimeType)}`,
                  data,
                });
                return;
              }
            }
          }
        } catch {
          // fall through to canvas fallback for loaded images
        }
      }
      if (imgEl && typeof document !== 'undefined' && typeof document.createElement === 'function') {
        try {
          const w = Number(imgEl.naturalWidth || imgEl.width || 0);
          const h = Number(imgEl.naturalHeight || imgEl.height || 0);
          if (w >= 64 && h >= 64) {
            const canvas = document.createElement('canvas');
            canvas.width = w;
            canvas.height = h;
            const ctx2d = canvas.getContext && canvas.getContext('2d');
            if (ctx2d) {
              ctx2d.drawImage(imgEl, 0, 0);
              const dataUrl = canvas.toDataURL('image/png');
              const m = dataUrl.match(/^data:([^;,]+);base64,([\s\S]+)$/i);
              if (m) {
                items.push({
                  kind,
                  mimeType: m[1].toLowerCase(),
                  filename: `${prefix}-${seq++}.png`,
                  data: m[2],
                });
              }
            }
          }
        } catch {
          // tainted cross-origin canvas; skip
        }
      }
    };

    const imgs = [...turnEl.querySelectorAll('img')].filter(img => {
      if (img.closest && img.closest('#rebound-autocontinue-host, model-thoughts, .thoughts-container, .thought-panel, bard-avatar, message-actions')) {
        return false;
      }
      const cls = String(img.className || '');
      const alt = String(img.getAttribute && img.getAttribute('alt') || '');
      if (/\b(?:avatar|profile-pic|user-icon|favicon)\b/i.test(`${cls} ${alt}`)) return false;
      const w = Number(img.naturalWidth || img.width || 0);
      const h = Number(img.naturalHeight || img.height || 0);
      if (w > 0 && w < 64 && h > 0 && h < 64) return false;
      return Boolean(img.currentSrc || img.src);
    });
    for (const img of imgs) {
      await pushFromSrc(img.currentSrc || img.src, 'image/png', 'image', img);
    }

    const svgs = [...turnEl.querySelectorAll('svg')].filter(svg => {
      if (svg.closest && svg.closest('#rebound-autocontinue-host, button, mat-icon, model-thoughts, .thoughts-container, message-actions')) {
        return false;
      }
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
        if (b64) {
          items.push({
            kind: 'svg',
            mimeType: 'image/svg+xml',
            filename: `${prefix}-${seq++}.svg`,
            data: b64,
          });
        }
      } catch {
        // ignore invalid svg
      }
    }

    const audios = [...turnEl.querySelectorAll('audio, audio source')];
    for (const a of audios) {
      const src = a.currentSrc || a.src || (a.getAttribute && a.getAttribute('src')) || '';
      if (src) await pushFromSrc(src, 'audio/wav', 'audio', null);
    }

    const videos = [...turnEl.querySelectorAll('video, video source')];
    for (const v of videos) {
      const src = v.currentSrc || v.src || (v.getAttribute && v.getAttribute('src')) || '';
      if (src) await pushFromSrc(src, 'video/mp4', 'video', null);
    }

    return items;
  }

  function sendBgRuntimeMsg(msg) {
    if (typeof window !== 'undefined' && typeof window.__reboundCdpSend === 'function') {
      return Promise.resolve(window.__reboundCdpSend(msg));
    }
    if (typeof chrome !== 'undefined' && chrome.runtime && typeof chrome.runtime.sendMessage === 'function') {
      return new Promise(resolve => {
        try {
          chrome.runtime.sendMessage(msg, resp => {
            const lastErr = (chrome.runtime && chrome.runtime.lastError && chrome.runtime.lastError.message) || '';
            if (lastErr) {
              resolve({ ok: false, error: lastErr });
              return;
            }
            resolve(resp || { ok: false, error: 'Empty extension reply' });
          });
        } catch (err) {
          resolve({ ok: false, error: String(err && err.message ? err.message : err) });
        }
      });
    }
    return Promise.resolve(null);
  }

  function bgSleep(ms) {
    const wait = Math.max(0, Number(ms) || 0);
    const hasBgTransport = (typeof window !== 'undefined' && typeof window.__reboundCdpSend === 'function')
      || (typeof chrome !== 'undefined' && chrome.runtime && typeof chrome.runtime.sendMessage === 'function');
    if (
      wait > 0 &&
      typeof document !== 'undefined' &&
      document.hidden &&
      hasBgTransport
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
        Promise.resolve(sendBgRuntimeMsg({ type: 'SLEEP_MS', ms: wait }))
          .then(finish, finish);
      });
    }
    return new Promise(resolve => setTimeout(resolve, wait));
  }

  function isVisible(el) {
    if (!el || !el.isConnected) return false;
    if (el.closest && el.closest('[hidden]')) return false;
    const minimized = typeof document !== 'undefined' &&
      document.hidden &&
      typeof window !== 'undefined' &&
      (window.innerWidth === 0 || window.innerHeight === 0);
    if (!minimized) {
      if (typeof el.getClientRects === 'function' && el.getClientRects().length === 0) return false;
      const rect = typeof el.getBoundingClientRect === 'function' ? el.getBoundingClientRect() : { width: 1, height: 1 };
      if (rect.width === 0 && rect.height === 0) return false;
    }
    if (typeof getComputedStyle === 'function') {
      const style = getComputedStyle(el);
      return style.display !== 'none' && style.visibility !== 'hidden' && style.opacity !== '0';
    }
    return true;
  }

  const INVISIBLE_EDITOR_CHARS_RE = /[\u200b-\u200f\u2028\u2029\u2060\ufeff\u034f\ufffc]/g;
  const KNOWN_COMPOSER_PLACEHOLDER_RE = /^(?:ask\s+gemini(?:\s+[\w.+-]+){0,2}|ask\s+a\s+follow[- ]?up|ask\s+anything|demande(?:r|z)?\s+[a\u00e0]\s+gemini(?:\s+[\w.+-]+){0,2}|pose(?:r|z)?\s+une\s+question(?:\s+[a\u00e0]\s+gemini|\s+de\s+suivi)?|enter\s+a\s+prompt(?:\s+(?:here|for\s+gemini))?|saisissez\s+un\s+prompt(?:\s+ici)?|type\s+(?:a\s+message|something)(?:\s+here)?|message\s+claude|message\s+(?:[a\u00e0]\s+)?deepseek|message\s+(?:[a\u00e0]\s+)?qwen|ask\s+qwen|reply\s+to\s+claude|how\s+can\s+i\s+help\s+you\s+today|comment\s+puis-je\s+vous\s+aider(?:\s+aujourd['\u2019]hui)?)[.?!\u2026\s]*$/i;

  function cleanEditorText(raw) {
    return String(raw || '').replace(INVISIBLE_EDITOR_CHARS_RE, '').replace(/\r\n/g, '\n').trim();
  }

  function isKnownPlaceholderText(cleaned, el) {
    if (!cleaned) return true;
    const low = cleaned.toLowerCase();
    const attrEls = [el, el && el.parentElement].filter(Boolean);
    for (const node of attrEls) {
      if (typeof node.getAttribute !== 'function') continue;
      for (const attr of ['aria-placeholder', 'data-placeholder', 'placeholder', 'aria-label']) {
        const val = node.getAttribute(attr);
        if (val && low === cleanEditorText(val).toLowerCase()) return true;
      }
    }
    return KNOWN_COMPOSER_PLACEHOLDER_RE.test(cleaned);
  }

  function getEditableText(el) {
    if (!el) return '';
    if (el.tagName === 'TEXTAREA' || el.tagName === 'INPUT') {
      const val = cleanEditorText(el.value || '');
      return isKnownPlaceholderText(val, el) ? '' : val;
    }
    const hasEmptyFlag = Boolean(
      (typeof el.getAttribute === 'function' && (
        el.getAttribute('data-empty') === 'true' ||
        el.getAttribute('data-is-empty') === 'true' ||
        el.getAttribute('aria-empty') === 'true'
      )) ||
      (el.classList && (
        el.classList.contains('ql-blank') ||
        el.classList.contains('is-empty') ||
        el.classList.contains('is-editor-empty')
      ))
    );
    if (hasEmptyFlag) {
      const rawBlank = cleanEditorText(el.textContent || '');
      if (!rawBlank || isKnownPlaceholderText(rawBlank, el)) return '';
    }
    let raw = typeof el.innerText === 'string' ? el.innerText : (el.textContent || '');
    if (raw && typeof el.cloneNode === 'function' && typeof el.querySelector === 'function') {
      try {
        const phQuery = '[aria-hidden="true"], [data-placeholder], [data-lexical-placeholder], [data-empty="true"], [data-is-empty="true"], .placeholder, .ql-placeholder, .is-empty, .is-editor-empty, [class*="placeholder" i]';
        if (el.querySelector(phQuery)) {
          const clone = el.cloneNode(true);
          if (clone && typeof clone.querySelectorAll === 'function') {
            clone.querySelectorAll(phQuery).forEach(n => {
              // In TipTap/ProseMirror, <p data-placeholder="Ask...">hello</p> keeps data-placeholder while non-empty.
              // Only remove a [data-placeholder] node if it is explicitly marked empty/placeholder or its text equals the placeholder.
              const hasExplicitHide = Boolean(
                (typeof n.getAttribute === 'function' && (
                  n.getAttribute('aria-hidden') === 'true' ||
                  n.getAttribute('data-empty') === 'true' ||
                  n.getAttribute('data-is-empty') === 'true' ||
                  n.hasAttribute('data-lexical-placeholder')
                )) ||
                (n.classList && (
                  n.classList.contains('placeholder') ||
                  n.classList.contains('ql-placeholder') ||
                  n.classList.contains('is-empty') ||
                  n.classList.contains('is-editor-empty')
                )) ||
                /\bplaceholder\b|placeholder[_-]/i.test(String(n.className || ''))
              );
              if (hasExplicitHide) {
                n.remove();
                return;
              }
              const dp = typeof n.getAttribute === 'function' ? cleanEditorText(n.getAttribute('data-placeholder') || '') : '';
              const nt = cleanEditorText(n.textContent || '');
              if (!nt || (dp && nt.toLowerCase() === dp.toLowerCase()) || isKnownPlaceholderText(nt, n)) {
                n.remove();
              }
            });
            raw = clone.textContent || '';
          }
        }
      } catch { /* ignore */ }
    }
    const cleaned = cleanEditorText(raw);
    if (!cleaned || isKnownPlaceholderText(cleaned, el)) return '';
    return cleaned;
  }

  function setEditableValue(el, text) {
    if (!el) return false;
    if (typeof el.focus === 'function') el.focus();
    if (el.tagName === 'TEXTAREA' || el.tagName === 'INPUT') {
      const proto = el.tagName === 'TEXTAREA'
        ? window.HTMLTextAreaElement.prototype
        : window.HTMLInputElement.prototype;
      const desc = Object.getOwnPropertyDescriptor(proto, 'value');
      if (desc && desc.set) desc.set.call(el, text);
      else el.value = text;
      el.dispatchEvent(new Event('input', { bubbles: true }));
      el.dispatchEvent(new Event('change', { bubbles: true }));
      return true;
    }
    if (el.isContentEditable || el.getAttribute('contenteditable') === 'true') {
      // Prefer Selection + execCommand('insertText') so Quill/Angular/React/Lexical internal state stays in sync
      // and clears the editor cleanly after submit (avoids stale prompt text left in the composer).
      try {
        const sel = typeof window.getSelection === 'function' ? window.getSelection() : null;
        if (sel && typeof document.createRange === 'function' && typeof document.execCommand === 'function') {
          const range = document.createRange();
          range.selectNodeContents(el);
          sel.removeAllRanges();
          sel.addRange(range);
          document.execCommand('delete', false);
          // Never insert on top of residual text if delete failed silently (prevents concatenated duplicates).
          if (!getEditableText(el)) {
            document.execCommand('insertText', false, text);
            // Note: on React/Lexical editors, Lexical calls preventDefault() on beforeinput after
            // updating its state & DOM, which makes execCommand('insertText') return false even on success.
            if (normalizeForCompare(getEditableText(el)) === normalizeForCompare(text)) {
              return true;
            }
          }
        }
      } catch {
        // fall through to DOM fallback
      }
      // Never destroy a Lexical editor's DOM tree with replaceChildren() if it already holds the prompt.
      if (normalizeForCompare(getEditableText(el)) === normalizeForCompare(text)) {
        return true;
      }
      el.replaceChildren();
      const lines = String(text || '').split('\n');
      for (const line of lines) {
        const p = document.createElement('p');
        if (line) p.textContent = line;
        else p.appendChild(document.createElement('br'));
        el.appendChild(p);
      }
      el.dispatchEvent(new InputEvent('input', { bubbles: true, data: text, inputType: 'insertText' }));
      el.dispatchEvent(new Event('change', { bubbles: true }));
      return true;
    }
    return false;
  }

  /**
   * Detects active voice dictation / audio recording in a chat website's composer
   * (Gemini Web, Claude.ai, ChatGPT, and generic speech-to-text controls).
   * Designed for zero false positives on idle microphone buttons.
   */
  const VOICE_ACTIVE_BTN_LABEL_RE = /\b(?:stop\s+(?:microphone|mic|dictat\w*|listening|recording|voice(?:\s+(?:input|mode|recording))?|audio(?:\s+recording)?)|cancel\s+(?:dictat\w*|recording|voice)|submit\s+dictat\w*|finish\s+(?:dictat\w*|recording)|end\s+(?:dictat\w*|recording|listening)|pause\s+(?:dictat\w*|recording)|mute\s+microphone|arreter\s+(?:le\s+micro(?:phone)?|l['’]?ecoute|la\s+dictee|l['’]?enregistrement|la\s+saisie\s+vocale)|annuler\s+(?:la\s+dictee|l['’]?enregistrement)|valider\s+la\s+dictee|terminer\s+(?:la\s+dictee|l['’]?enregistrement)|ecoute\s+en\s+cours)\b/i;
  const VOICE_MIC_BTN_RE = /\b(?:mic|micro|microphone|dictat\w*|dictee|voice|speech|voix|vocal|audio[-_\s]?input)\b/i;
  const VOICE_ACTIVE_CLASS_RE = /(?:^|[\s_-])(?:recording|listening|dictating|transcribing|mic[-_]?active|is[-_]?recording|is[-_]?listening|speech[-_]?active|voice[-_]?active)(?:$|[\s_-])/i;
  const VOICE_STATUS_TEXT_RE = /^(?:listening|speak\s+now|recording|transcribing|dictating|processing\s+audio|voice\s+input|ecoute\s+en\s+cours|parlez(?:\s+maintenant)?|enregistrement(?:\s+en\s+cours)?|transcription(?:\s+en\s+cours)?|dictee\s+en\s+cours)[.\u2026!\s]*$/i;

  function toAsciiLower(raw) {
    const s = String(raw || '');
    return (s.normalize ? s.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : s).toLowerCase().trim();
  }

  function isMicLaunchButton(el) {
    if (!el || typeof el.getAttribute !== 'function') return false;
    const btn = el.tagName === 'BUTTON' || el.getAttribute('role') === 'button'
      ? el
      : (el.closest ? el.closest('button, [role="button"]') : null);
    if (!btn) return false;
    const meta = `${btn.getAttribute('aria-label') || ''} ${btn.getAttribute('title') || ''} ${btn.getAttribute('data-testid') || ''} ${btn.getAttribute('data-test-id') || ''} ${cleanButtonLabel(btn)}`;
    const norm = toAsciiLower(meta);
    if (!norm) return false;
    if (VOICE_ACTIVE_BTN_LABEL_RE.test(norm)) return true;
    return VOICE_MIC_BTN_RE.test(norm);
  }

  function detectActiveVoiceDictation(doc, adapter) {
    const root = doc || (typeof document !== 'undefined' ? document : null);
    const none = { active: false, source: 'none', detail: '' };
    if (!root) return none;
    if (adapter && typeof adapter.detectActiveVoiceDictation === 'function') {
      const custom = adapter.detectActiveVoiceDictation(root);
      if (custom && custom.active) return custom;
    }
    const comp = adapter && typeof adapter.findComposer === 'function' ? adapter.findComposer(root) : null;
    const zone = (adapter && typeof adapter.findComposerZone === 'function' ? adapter.findComposerZone(root) : null)
      || (comp && comp.closest && comp.closest('input-container, .input-area-container, .input-area, fieldset, form, [class*="composer" i]'))
      || (comp && comp.parentElement && comp.parentElement.parentElement)
      || (comp && comp.parentElement)
      || comp;

    const ignoreEl = el => !el || !isVisible(el) || Boolean(
      el.closest && el.closest('#rebound-autocontinue-host, #gm-neon-dock-wrap, model-response, [data-testid="model-response"], [data-testid="assistant-message"], user-query, [data-testid="user-prompt-bubble"], [data-testid="user-message"], nav, aside')
    );

    // 1. Composer placeholder / aria-placeholder switched to "Listening..." / "Speak now..." / "Transcribing..."
    if (comp && typeof comp.getAttribute === 'function') {
      const ph = toAsciiLower(
        comp.getAttribute('placeholder') ||
        comp.getAttribute('data-placeholder') ||
        comp.getAttribute('aria-placeholder') ||
        ''
      );
      if (ph && VOICE_STATUS_TEXT_RE.test(ph)) {
        return { active: true, source: 'composer_placeholder', detail: ph };
      }
    }

    const scope = (zone && typeof zone.querySelectorAll === 'function') ? zone : root;
    if (!scope || typeof scope.querySelectorAll !== 'function') return none;

    // 2. Active dictation/recording buttons inside composer zone
    const btns = [...scope.querySelectorAll('button, [role="button"]')];
    for (const b of btns) {
      if (ignoreEl(b)) continue;
      const aria = b.getAttribute('aria-label') || '';
      const title = b.getAttribute('title') || '';
      const testid = b.getAttribute('data-testid') || b.getAttribute('data-test-id') || '';
      const txt = cleanButtonLabel(b);
      const norm = toAsciiLower(`${aria} ${title} ${testid} ${txt}`);
      if (norm && VOICE_ACTIVE_BTN_LABEL_RE.test(norm)) {
        return { active: true, source: 'voice_stop_button', detail: (aria || title || txt || 'dictating').trim().slice(0, 48) };
      }
      if (norm && VOICE_MIC_BTN_RE.test(norm)) {
        const pressed = b.getAttribute('aria-pressed') === 'true';
        const dataState = toAsciiLower(b.getAttribute('data-state') || '');
        const dataRec = b.getAttribute('data-recording') === 'true' || b.getAttribute('data-listening') === 'true';
        const cls = String(b.className || '');
        const stateActive = pressed || dataRec || /^(?:recording|listening|dictating|transcribing|active|on)$/.test(dataState) || VOICE_ACTIVE_CLASS_RE.test(cls);
        if (stateActive) {
          return { active: true, source: 'voice_mic_active', detail: (aria || title || 'voice active').trim().slice(0, 48) };
        }
        const activeIcon = b.querySelector && b.querySelector(
          'mat-icon[fonticon="stop"], mat-icon[fonticon="stop_circle"], mat-icon[fonticon="graphic_eq"], mat-icon[data-mat-icon-name="stop"], mat-icon[data-mat-icon-name="graphic_eq"]'
        );
        if (activeIcon && isVisible(activeIcon)) {
          return { active: true, source: 'voice_mic_icon', detail: (aria || 'voice recording').trim().slice(0, 48) };
        }
      }
    }

    // 3. Dedicated dictation waveform / recording / transcribing indicators inside composer zone
    if (zone && typeof zone.querySelectorAll === 'function') {
      const indicatorSelectors = [
        '[data-recording="true"]',
        '[data-listening="true"]',
        '[data-dictating="true"]',
        '[data-testid*="dictation" i][data-state="active" i]',
        '[data-testid*="recording" i]',
        '[data-testid*="waveform" i]',
        '[data-testid*="voice-visualizer" i]',
        '[class*="dictation-wave" i]',
        '[class*="voice-wave" i]',
        '[class*="audio-wave" i]',
        '[class*="recording-indicator" i]',
        '[class*="speech-recording" i]',
        '[class*="listening-indicator" i]',
      ];
      for (const sel of indicatorSelectors) {
        let hits = [];
        try { hits = [...zone.querySelectorAll(sel)]; } catch { hits = []; }
        for (const el of hits) {
          if (ignoreEl(el)) continue;
          return { active: true, source: 'voice_indicator', detail: 'voice recording' };
        }
      }
      const statusNodes = [...zone.querySelectorAll('[role="status"], [aria-live], .speech-status, [class*="dictat" i], [class*="transcrib" i], [class*="listening" i]')];
      for (const el of statusNodes) {
        if (ignoreEl(el)) continue;
        if (comp && (el === comp || (typeof comp.contains === 'function' && comp.contains(el)))) continue;
        const t = toAsciiLower(el.textContent || '');
        if (t && t.length <= 48 && VOICE_STATUS_TEXT_RE.test(t)) {
          return { active: true, source: 'voice_status', detail: String(el.textContent || '').trim().slice(0, 48) };
        }
      }
    }

    return none;
  }

  /**
   * Unified composer draft / attachment inspector (single source of truth).
   * Combines positive DOM evidence with app ground-truth (Send button state),
   * active voice dictation state, auto-continue provenance (autoInjectedPrompts),
   * post-submit grace, and user dismissal.
   */
  function inspectComposerDraft(doc, adapter, ctx) {
    const root = doc || (typeof document !== 'undefined' ? document : null);
    const c = ctx || {};
    const now = Number(c.now || Date.now());
    const baseEmpty = (sendState, suppressedReason) => ({
      hasDraft: false,
      kind: 'none',
      hasAttachment: false,
      hasText: false,
      uploading: false,
      isTyping: false,
      isDictating: false,
      dictationSource: 'none',
      dictationDetail: '',
      text: '',
      attachmentSource: 'none',
      attachmentDetail: '',
      preview: '',
      source: 'none',
      sendState: sendState || 'unknown',
      suppressedReason: suppressedReason || '',
      signature: '',
    });
    if (!root || !adapter) return baseEmpty('unknown', 'no_adapter');
    if (c.inPostSubmitGrace) return baseEmpty('unknown', 'post_submit_grace');

    const sendState = typeof adapter.getComposerSendState === 'function'
      ? adapter.getComposerSendState(root)
      : 'unknown';
    const voiceInfo = detectActiveVoiceDictation(root, adapter);
    const recentVoiceClick = Boolean(c.lastVoiceBtnClickAt && (now - Number(c.lastVoiceBtnClickAt) < 1800));
    const isDictating = Boolean((voiceInfo && voiceInfo.active) || recentVoiceClick);
    const isTyping = Boolean(isDictating || (c.lastComposerInputAt && (now - Number(c.lastComposerInputAt) < 2500)));
    const recentlyAttached = Boolean(c.lastComposerAttachAt && (now - Number(c.lastComposerAttachAt) < 5000));

    // 1. Attachment inspection (positive-evidence only — NEVER short-circuits text inspection!)
    let attInfo = { attached: false, source: 'none', detail: '' };
    if (typeof adapter.inspectComposerAttachment === 'function') {
      attInfo = adapter.inspectComposerAttachment(root) || attInfo;
    } else if (typeof adapter.hasComposerAttachment === 'function' && adapter.hasComposerAttachment(root)) {
      attInfo = { attached: true, source: 'adapter', detail: 'staged attachment' };
    }
    let hasAttachment = false;
    let uploading = false;
    let attDetail = '';
    let attSource = 'none';
    if (attInfo.attached) {
      const appSaysEmpty = sendState === 'disabled' || sendState === 'mic_only';
      const strongAttachProof = attInfo.source === 'upload_progress' || attInfo.source === 'remove_button' || recentlyAttached;
      if (!appSaysEmpty || strongAttachProof) {
        hasAttachment = true;
        uploading = attInfo.source === 'upload_progress';
        attSource = attInfo.source || 'attachment';
        attDetail = String(attInfo.detail || 'staged attachment').trim();
      }
    }

    // 2. Composer text inspection (always runs, even when attachments are staged)
    const comp = typeof adapter.findComposer === 'function' ? adapter.findComposer(root) : null;
    const rawText = comp ? getEditableText(comp) : '';
    let validText = '';
    let suppressedReason = '';
    if (rawText) {
      const extraStale = Array.isArray(c.autoInjectedPrompts) ? c.autoInjectedPrompts : [];
      if (isStaleAutoContinueText(rawText, '', c.lastSubmittedPrompt || '', extraStale)) {
        suppressedReason = 'stale_auto_prompt';
      } else if (
        c.lastUserSubmitAt &&
        (now - Number(c.lastUserSubmitAt) < 8000) &&
        c.lastUserSubmittedText &&
        normalizeForCompare(rawText) === normalizeForCompare(c.lastUserSubmittedText)
      ) {
        suppressedReason = 'post_submit_residual';
      } else if (!hasAttachment && !isDictating && (sendState === 'disabled' || sendState === 'mic_only') && !isTyping) {
        // Cross-check with app's own Send button state when no attachment or voice dictation is active:
        // if Send is disabled or Mic-only and the user is NOT actively typing/dictating,
        // any remaining text in the contenteditable node is a phantom placeholder / UI chrome artifact.
        suppressedReason = 'send_disabled_phantom';
      } else {
        validText = rawText;
      }
    }

    const hasText = Boolean(validText);
    if (!hasAttachment && !hasText && !isDictating) {
      return baseEmpty(sendState, suppressedReason);
    }

    const dictSource = (voiceInfo && voiceInfo.active) ? voiceInfo.source : (recentVoiceClick ? 'voice_click' : 'none');
    const dictDetail = (voiceInfo && voiceInfo.active) ? String(voiceInfo.detail || '') : (recentVoiceClick ? 'starting microphone' : '');
    const kind = hasAttachment && hasText
      ? 'mixed'
      : (hasAttachment ? 'attachment' : (hasText ? 'text' : 'dictation'));
    const txtNorm = hasText ? normalizeForCompare(validText) : '';
    const sig = kind === 'mixed'
      ? `mix:${attSource}:${fnv1aHex(attDetail)}:${fnv1aHex(txtNorm)}`
      : kind === 'attachment'
        ? `att:${attSource}:${fnv1aHex(attDetail)}`
        : kind === 'dictation'
          ? `voice:${dictSource}`
          : `txt:${fnv1aHex(txtNorm)}`;

    if (!isDictating && c.dismissedDraftSig && c.dismissedDraftSig === sig) {
      return baseEmpty(sendState, 'user_dismissed');
    }

    const textPreview = hasText ? validText.replace(/\s+/g, ' ').slice(0, 56) : '';
    const preview = kind === 'mixed'
      ? `📎 ${textPreview || attDetail.slice(0, 48)}`
      : kind === 'attachment'
        ? attDetail.slice(0, 64)
        : kind === 'dictation'
          ? (dictDetail || 'voice dictation')
          : textPreview;

    return {
      hasDraft: true,
      kind,
      hasAttachment,
      hasText,
      uploading,
      isTyping,
      isDictating,
      dictationSource: dictSource,
      dictationDetail: dictDetail,
      text: validText,
      attachmentSource: attSource,
      attachmentDetail: attDetail,
      preview,
      source: kind === 'dictation' ? dictSource : (kind === 'mixed' ? 'composer_mixed' : (hasAttachment ? attSource : 'composer_text')),
      sendState,
      suppressedReason: '',
      signature: sig,
    };
  }

  /**
   * Pure decision helper for queued user drafts (Enter pressed while streaming)
   * and idle-draft auto-send (supports text, attachment-only, and mixed attachment+text drafts).
   */
  function resolveQueuedDraftAction(draftInfo, opts) {
    const o = opts || {};
    const hasDraft = Boolean(draftInfo && draftInfo.hasDraft && draftInfo.signature);
    if (!hasDraft) {
      return {
        action: 'none',
        clearQueue: Boolean(o.queuedDraftSig),
        resetIdleClock: true,
        startIdleClock: false,
        remainingSec: 0,
        reason: '',
      };
    }
    const sendUnavailable = draftInfo.sendState === 'disabled' || draftInfo.sendState === 'mic_only';
    const uploading = Boolean(draftInfo.uploading);
    const dictating = Boolean(draftInfo.isDictating || draftInfo.kind === 'dictation');
    if (dictating) {
      return {
        action: o.queuedDraftSig ? 'wait_queued' : 'wait_draft',
        clearQueue: false,
        resetIdleClock: true,
        startIdleClock: false,
        remainingSec: 0,
        reason: 'user_dictating',
      };
    }
    if (o.queuedDraftSig) {
      if (o.queuedDraftSig !== draftInfo.signature) {
        return {
          action: 'cancel_queue',
          clearQueue: true,
          resetIdleClock: true,
          startIdleClock: false,
          remainingSec: 0,
          reason: 'draft_edited',
        };
      }
      if (o.isGenerating || o.pendingUserTurn) {
        return {
          action: 'wait_queued',
          clearQueue: false,
          resetIdleClock: true,
          startIdleClock: false,
          remainingSec: 0,
          reason: 'queued_until_turn_end',
        };
      }
      if (draftInfo.isTyping || uploading || sendUnavailable) {
        return {
          action: 'wait_queued',
          clearQueue: false,
          resetIdleClock: true,
          startIdleClock: false,
          remainingSec: 0,
          reason: uploading ? 'attachment_uploading' : (sendUnavailable ? 'send_not_ready' : 'user_typing_draft'),
        };
      }
      return {
        action: 'send_queued',
        clearQueue: false,
        resetIdleClock: true,
        startIdleClock: false,
        remainingSec: 0,
        reason: 'user_queued_draft',
      };
    }
    if (o.autoSendIdleDraft && (!o.idleDraftPausedSig || o.idleDraftPausedSig !== draftInfo.signature)) {
      if (o.isGenerating || o.pendingUserTurn || draftInfo.isTyping || uploading || sendUnavailable) {
        return {
          action: 'wait_draft',
          clearQueue: false,
          resetIdleClock: true,
          startIdleClock: false,
          remainingSec: 0,
          reason: uploading ? 'attachment_uploading' : (sendUnavailable ? 'send_not_ready' : 'draft_active'),
        };
      }
      const delayMs = Math.max(3, Math.min(120, Number(o.idleDraftDelaySec || DEFAULT_CONFIG.idleDraftDelaySec || 10))) * 1000;
      const since = Number(o.idleDraftSince || 0);
      const nowTs = Number(o.now || Date.now());
      if (!since) {
        return {
          action: 'countdown_idle',
          clearQueue: false,
          resetIdleClock: false,
          startIdleClock: true,
          remainingSec: Math.ceil(delayMs / 1000),
          reason: 'idle_draft_countdown',
        };
      }
      const elapsed = Math.max(0, nowTs - since);
      if (elapsed >= delayMs) {
        return {
          action: 'send_idle',
          clearQueue: false,
          resetIdleClock: true,
          startIdleClock: false,
          remainingSec: 0,
          reason: 'idle_draft_autosend',
        };
      }
      return {
        action: 'countdown_idle',
        clearQueue: false,
        resetIdleClock: false,
        startIdleClock: false,
        remainingSec: Math.max(1, Math.ceil((delayMs - elapsed) / 1000)),
        reason: 'idle_draft_countdown',
      };
    }
    return {
      action: 'wait_draft',
      clearQueue: false,
      resetIdleClock: true,
      startIdleClock: false,
      remainingSec: 0,
      reason: 'draft_locked',
    };
  }

  const GEMINI_STOP_QUERY = [
    'button[aria-label*="Stop response" i]',
    'button[aria-label*="Stop generating" i]',
    'button[aria-label="Stop" i]',
    'button[aria-label*="Stop" i][class*="send"]',
    'button[aria-label*="Arr\u00eater" i]',
    'button[aria-label*="Interrompre" i]',
    'button.stop-button',
    '.send-button.stop',
    'mat-icon[fonticon="stop"]',
    'mat-icon[data-mat-icon-name="stop"]',
  ].join(', ');

  const GEMINI_CHROME_STRIP = [
    'model-thoughts',
    '.thoughts-container',
    '.thought-panel',
    'message-actions',
    '[role="toolbar"]',
    '.response-footer',
    '.buttons-container',
    'mat-icon',
    'button',
  ].join(', ');

  const GEMINI_CONTENT_CHROME_STRIP = [
    'model-thoughts',
    '.thoughts-container',
    '.thought-panel',
    'message-actions',
    '[role="toolbar"]',
    '.response-footer',
    '.buttons-container',
    'mat-icon',
  ].join(', ');

  const GEMINI_RESPONSE_ACTIONS_QUERY = [
    'message-actions',
    '[data-test-id="message-actions"]',
    '[data-testid="chat-response-action-bar"]',
    '[data-testid="response-thumbs-up-button"]',
    '.response-footer',
    '.buttons-container',
    'thumb-up-button',
    '[role="toolbar"][aria-label*="Response actions" i]',
    '[role="toolbar"][aria-label*="Actions sur la r\u00e9ponse" i]',
    '[role="toolbar"][aria-label*="Actions de r\u00e9ponse" i]',
    'button[aria-label*="Good response" i]',
    'button[aria-label*="Bonne r\u00e9ponse" i]',
    'button[aria-label*="Bad response" i]',
    'button[aria-label*="Mauvaise r\u00e9ponse" i]',
    'button[aria-label*="Copy response" i]',
    'button[aria-label*="Copier la r\u00e9ponse" i]',
  ].join(', ');

  const GEMINI_MODEL_TURN_LABEL_RE = /^(?:gemini|model|assistant)(?:\s*\((?:turn|tour)\s+\d+\))?$/i;
  const GEMINI_USER_TURN_LABEL_RE = /^(?:you|vous|user|utilisateur)(?:\s*\((?:turn|tour)\s+\d+\))?$/i;

  function isGeminiTurnAncestor(el, turns, lastTurn) {
    if (!el || !lastTurn || !Array.isArray(turns) || turns.length <= 1) return false;
    if (lastTurn === el || (typeof lastTurn.contains === 'function' && lastTurn.contains(el))) return false;
    for (let i = 0; i < turns.length - 1; i++) {
      const t = turns[i];
      if (t && (t === el || (typeof t.contains === 'function' && t.contains(el)))) return true;
    }
    const ownerTurn = typeof el.closest === 'function'
      ? el.closest('model-response, [data-testid="model-response"], [data-test-id="model-response"], message-content.model-response-text, .model-response-text, [data-message-author-role="model"], [data-turn-role="model"], [data-message-author-role="assistant"], [data-turn-role="assistant"]')
      : null;
    return Boolean(ownerTurn && ownerTurn !== lastTurn && !(typeof lastTurn.contains === 'function' && lastTurn.contains(ownerTurn)));
  }

  function collectNodeTextWithShadow(node, stripSelector) {
    if (!node) return '';
    if (node.nodeType === 3) return String(node.nodeValue || '');
    if (node.nodeType === 1) {
      if (stripSelector && typeof node.matches === 'function') {
        try {
          if (node.matches(stripSelector)) return '';
        } catch {
          // ignore selector errors
        }
      }
      if (node.tagName === 'BR') return '\n';
    }
    let out = '';
    if (node.shadowRoot && node.shadowRoot.childNodes) {
      for (const ch of node.shadowRoot.childNodes) {
        out += collectNodeTextWithShadow(ch, stripSelector);
      }
    }
    if (node.childNodes) {
      for (const ch of node.childNodes) {
        out += collectNodeTextWithShadow(ch, stripSelector);
      }
    }
    return out;
  }

  function cleanButtonLabel(btn) {
    if (!btn) return '';
    const stripIconArtifacts = s => String(s || '')
      .replace(/^(?:[\u21a9\u21aa\u21b3\u21b5\u2192\u279c\u25b6\u25b8\u27a1\ufe0f]+|(?:subdirectory_arrow_right|turn_right|arrow_forward|reply|send|arrow_upward|north))\s*/i, '')
      .replace(/\s+(?:subdirectory_arrow_right|turn_right|arrow_forward|reply)$/i, '')
      .replace(/\s+/g, ' ')
      .trim();
    try {
      const clone = btn.cloneNode(true);
      if (typeof clone.querySelectorAll === 'function') {
        clone.querySelectorAll('mat-icon, .google-symbols, .material-symbols-outlined, .material-symbols-rounded, .material-symbols-sharp, .material-icons, svg, [aria-hidden="true"]').forEach(n => n.remove());
      }
      const txt = stripIconArtifacts(clone.textContent || '');
      if (txt) return txt;
    } catch {
      // fall through
    }
    return stripIconArtifacts(btn.getAttribute('aria-label') || '');
  }

  function hasNegativeSiblingButton(btn) {
    const parent = btn && btn.parentElement;
    if (!parent) return false;
    const sibs = [...parent.querySelectorAll('button, [role="button"]')];
    return sibs.some(s => {
      if (s === btn) return false;
      const lbl = cleanButtonLabel(s);
      const ascii = lbl.normalize ? lbl.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : lbl;
      return /^(no|non|no,?\s*thanks|non,?\s*merci|cancel|annuler|dismiss|ignorer)$/i.test(ascii);
    });
  }

  function hasRefusalSiblingButton(btn) {
    const containers = [btn && btn.parentElement, btn && btn.parentElement && btn.parentElement.parentElement].filter(Boolean);
    for (const parent of containers) {
      const sibs = [...parent.querySelectorAll('button, [role="button"]')];
      if (sibs.length > 8) continue;
      const hit = sibs.some(s => {
        if (s === btn) return false;
        const lbl = cleanButtonLabel(s);
        const ascii = lbl.normalize ? lbl.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : lbl;
        return /^(deny|decline|reject|cancel|skip|dismiss|block|don['’]?t\s+allow|do\s+not\s+allow|no|non|refuser|rejeter|annuler|ignorer|bloquer|ne\s+pas\s+autoriser)$/i.test(ascii);
      });
      if (hit) return true;
    }
    return false;
  }

  // The model menu of the Gemini composer (attributes read on the live page, 2027-01-01). Paid offers sit beside the models.
  const GEMINI_MODEL_OPTION = '[role="menuitemradio"][data-test-id^="bard-mode-option"]';
  const GEMINI_PAID_OPTION = /upsell|\bcarbon\b|\bultra\b/i;

  async function openGeminiModels(root) {
    const read = () => [...root.querySelectorAll(GEMINI_MODEL_OPTION)].filter(isVisible).map(el => ({
      el,
      id: String(el.getAttribute('data-mode-id') || el.getAttribute('data-test-id') || ''),
      label: String(el.textContent || '').replace(/\s+/g, ' ').trim(),
      checked: el.getAttribute('aria-checked') === 'true',
      usable: el.getAttribute('aria-disabled') !== 'true' && !GEMINI_PAID_OPTION.test(`${el.getAttribute('data-test-id')} ${el.textContent || ''}`),
    }));
    let list = read();
    if (list.length) return list;
    const opener = root.querySelector('[data-test-id="bard-mode-menu-button"]');
    if (!opener) return [];
    opener.click();
    for (let i = 0; i < 20 && !list.length; i += 1) {
      await bgSleep(100);
      list = read();
    }
    return list;
  }

  /** Takes the model with this id. True once the menu shows it as the current one; the menu is always left closed. */
  async function takeGeminiModel(root, id) {
    const wanted = (await openGeminiModels(root)).find(m => m.id === id);
    if (wanted) {
      wanted.el.click();
      await bgSleep(300);
    }
    const now = await openGeminiModels(root);
    const opener = root.querySelector('[data-test-id="bard-mode-menu-button"]');
    if (now.length && opener) {
      const current = now.find(m => m.checked);
      if (current) current.el.click(); else opener.click();
      await bgSleep(200);
    }
    return Boolean(now.find(m => m.checked && m.id === id));
  }

  registerAdapter('gemini', {
    /**
     * At the limit: takes the first free model that can still answer.
     * The banner can stay on screen although the model taken answers (seen live 2027-01-02), so it only proves a model is free when it
     * goes away. When it never does, the lightest model is kept (`unsure`): only the answer to the closing tells.
     */
    async takeFreeModel(doc) {
      const root = doc || document;
      const models = await openGeminiModels(root);
      const from = models.find(m => m.checked);
      const others = models.filter(m => !m.checked && m.usable);
      if (!from) return { ok: false, tried: 0 };
      for (const to of others) {
        if (!(await takeGeminiModel(root, to.id))) continue;
        // The banner goes away a moment after the change; twice in a row, or it is only being redrawn.
        let clear = 0;
        for (let i = 0; i < 10 && clear < 2; i += 1) {
          await bgSleep(300);
          clear = this.detectRateLimit(root) ? 0 : clear + 1;
        }
        if (clear >= 2) return { ok: true, from: { id: from.id, label: from.label }, to: { id: to.id, label: to.label } };
      }
      const first = models.find(m => m.usable);
      if (first && await takeGeminiModel(root, first.id)) {
        return { ok: true, unsure: true, from: { id: from.id, label: from.label }, to: { id: first.id, label: first.label } };
      }
      await takeGeminiModel(root, from.id);
      return { ok: false, tried: others.length };
    },
    /** Puts back the model taken away by takeFreeModel(), unless the user chose another one since. */
    async putModelBack(doc, change) {
      const root = doc || document;
      const current = (await openGeminiModels(root)).find(m => m.checked);
      const kept = Boolean(current && current.id !== change.to.id);
      const done = await takeGeminiModel(root, kept ? current.id : change.from.id);
      return kept ? 'kept' : done;
    },
    label: 'Gemini Web',
    supportsProjectSelector: false,
    supportsQuotaMonitor: true,
    quotaSupportLabel: 'Gemini Web (5h/7d live quota + limit banner)',
    matchesHost(host) {
      return host === 'gemini.google.com' || host.endsWith('.gemini.google.com');
    },
    findStopButton(doc) {
      const root = doc || document;
      const excludedStopScope = '#rebound-autocontinue-host, #gm-neon-dock-wrap, model-response, [data-testid="model-response"], [data-test-id="model-response"], user-query, [data-testid="user-prompt-bubble"], [aria-label^="Gemini (turn"], [aria-label^="You (turn"], section[aria-label="Gemini"], section[aria-label="You"], nav, aside, header, [role="navigation"]';
      const nodes = root.querySelectorAll(GEMINI_STOP_QUERY);
      for (const n of nodes) {
        const btn = n.tagName === 'BUTTON' ? n : n.closest('button');
        if (!btn || (btn.closest && btn.closest(excludedStopScope))) continue;
        if (btn.disabled || btn.getAttribute('aria-disabled') === 'true' || !isVisible(btn)) continue;
        const lbl = `${(btn.getAttribute && btn.getAttribute('aria-label')) || ''} ${(btn.getAttribute && btn.getAttribute('title')) || ''} ${cleanButtonLabel(btn)}`;
        if (isNonGenerationStopLabel(lbl)) continue;
        return btn;
      }
      const sendBtns = root.querySelectorAll('button.send-button, button[aria-label*="Send" i], button[aria-label*="Envoyer" i]');
      for (const sendBtn of sendBtns) {
        if ((sendBtn.closest && sendBtn.closest(excludedStopScope)) || !isVisible(sendBtn)) continue;
        if (sendBtn.disabled || sendBtn.getAttribute('aria-disabled') === 'true') continue;
        const lbl = `${sendBtn.getAttribute('aria-label') || ''} ${cleanButtonLabel(sendBtn)}`;
        const ascii = lbl.normalize ? lbl.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : lbl;
        if (isNonGenerationStopLabel(ascii)) continue;
        if (/\b(stop|arreter|interrompre)\b/i.test(ascii)) return sendBtn;
        const iconTxt = (sendBtn.querySelector('mat-icon, .google-symbols')?.textContent || '').trim();
        if (/^stop(_circle)?$/i.test(iconTxt)) return sendBtn;
        if (sendBtn.querySelector('.stop-icon, [class*="stop-icon"]')) return sendBtn;
        // Only treat an inline SVG <rect> as a Stop square when the button is NOT explicitly labeled Send/Envoyer
        // and the SVG has no arrow <path>/<polygon> (avoids false positives on clipPath/bounding-box rects).
        if (!/\b(send|envoyer|submit)\b/i.test(ascii)) {
          const svgs = sendBtn.querySelectorAll('svg');
          for (const svg of svgs) {
            if (svg.querySelector('path, polygon')) continue;
            const rects = [...svg.querySelectorAll('rect')].filter(r => {
              if (r.closest('defs, clipPath, mask')) return false;
              const fill = String(r.getAttribute('fill') || '').trim().toLowerCase();
              return fill !== 'none' && fill !== 'transparent';
            });
            if (rects.length === 1) return sendBtn;
          }
        }
      }
      return null;
    },
    isGenerating(doc) {
      const root = doc || document;
      if (this.findStopButton(root)) return true;
      const turns = this.findModelTurns(root);
      const lastTurn = turns.length ? turns[turns.length - 1] : null;
      const isInEarlierTurn = el => isGeminiTurnAncestor(el, turns, lastTurn);
      const lastTurnHasActions = Boolean(
        lastTurn &&
        typeof lastTurn.querySelectorAll === 'function' &&
        [...lastTurn.querySelectorAll(GEMINI_RESPONSE_ACTIONS_QUERY)].some(isVisible)
      );
      // Once there is no Stop button and the finished response toolbar (thumbs/copy/redo) is visible,
      // any leftover aria-busy, progress bar, bard-avatar[is-loading], or .response-streaming node is stale.
      if (lastTurnHasActions) return false;
      if (lastTurn && isMcpConnectingText(this.extractTurnText(lastTurn))) {
        return true;
      }
      const busyScope = lastTurn || root;
      const busyNodes = busyScope.querySelectorAll(
        '[aria-busy="true"], mat-progress-bar, bard-avatar[is-loading="true"], .response-streaming, [data-streaming="true"]'
      );
      for (const n of busyNodes) {
        if (n.closest('#rebound-autocontinue-host') || isInEarlierTurn(n) || !isVisible(n)) continue;
        return true;
      }
      return false;
    },
    findModelTurns(doc) {
      const root = doc || document;
      const strategies = [
        () => [...root.querySelectorAll('model-response')],
        () => [...root.querySelectorAll('[data-testid="model-response"], [data-test-id="model-response"]')],
        () => [...root.querySelectorAll('message-content.model-response-text, .model-response-text')],
        () => [...root.querySelectorAll('[data-message-author-role="model"], [data-turn-role="model"], [data-message-author-role="assistant"], [data-turn-role="assistant"]')],
        // React / Base UI Gemini Web (e.g. Google Pro AI / Trial profiles): section[aria-label="Gemini"] or ARIA turn groups like "Gemini (turn 7)"
        () => [...root.querySelectorAll('[aria-label]')].filter(el => {
          if (!el || (el.closest && el.closest('nav, aside, header, form, [role="navigation"]'))) return false;
          const lbl = String((el.getAttribute && el.getAttribute('aria-label')) || '').trim();
          if (!GEMINI_MODEL_TURN_LABEL_RE.test(lbl)) return false;
          // Bare "Gemini" without "(turn N)" must be a structural turn container (section/article/role=group), not a brand logo/link
          if (/^(?:gemini|model|assistant)$/i.test(lbl)) {
            const tag = String(el.tagName || '').toUpperCase();
            const role = String((el.getAttribute && el.getAttribute('role')) || '').toLowerCase();
            return tag === 'SECTION' || tag === 'ARTICLE' || role === 'group' || role === 'article';
          }
          return true;
        }),
        () => [...root.querySelectorAll('structured-content-container, .response-container-content')],
        // Structural fallback: anchor on visible Response actions toolbars when turn wrapper labels change
        () => {
          const bars = [...root.querySelectorAll('[role="toolbar"][aria-label*="Response actions" i], [role="toolbar"][aria-label*="Actions sur la r\u00e9ponse" i], [role="toolbar"][aria-label*="Actions de r\u00e9ponse" i]')];
          const found = [];
          for (const bar of bars) {
            if (!bar || (bar.closest && bar.closest('#rebound-autocontinue-host'))) continue;
            const turn = (bar.closest && bar.closest('[role="group"], article, section, [data-turn-id], [data-message-id]')) || bar.parentElement;
            if (turn && !found.includes(turn)) found.push(turn);
          }
          return found;
        },
      ];
      for (const fn of strategies) {
        let list = fn().filter(el => {
          if (!el || !el.isConnected) return false;
          if (el.closest && el.closest('#rebound-autocontinue-host, user-query')) return false;
          const lbl = String((el.getAttribute && el.getAttribute('aria-label')) || '').trim();
          if (GEMINI_USER_TURN_LABEL_RE.test(lbl)) return false;
          return true;
        });
        if (list.length > 1) {
          list = list.filter(el => !list.some(other => other !== el && other.contains && other.contains(el)));
        }
        if (!list.length) continue;
        // Trim trailing hidden or stray empty model-response shells when an earlier turn has text
        // and no newer user-query sits between them (preserves pending unanswered turns).
        if (list.length > 1) {
          const userTurns = this.findUserTurns(root);
          const lastUser = userTurns.length ? userTurns[userTurns.length - 1] : null;
          while (list.length > 1) {
            const tail = list[list.length - 1];
            const prev = list[list.length - 2];
            const tailVisible = isVisible(tail);
            const tailText = this.extractTurnText(tail);
            if (tailVisible && tailText) break;
            const userBetween = Boolean(
              lastUser &&
              prev &&
              typeof prev.compareDocumentPosition === 'function' &&
              (prev.compareDocumentPosition(lastUser) & 4)
            );
            if (userBetween && tailVisible) break;
            if (!tailVisible || (!tailText && this.extractTurnText(prev))) {
              list.pop();
            } else {
              break;
            }
          }
        }
        return list;
      }
      return [];
    },
    findUserTurns(doc) {
      const root = doc || document;
      const strategies = [
        () => [...root.querySelectorAll('user-query')],
        () => [...root.querySelectorAll('[data-message-author-role="user"], [data-turn-role="user"], .user-query-container, [id^="user-query-content"]')],
        () => [...root.querySelectorAll('[data-testid="user-prompt-bubble"], [data-test-id="user-prompt-bubble"]')],
        // React / Base UI Gemini Web: section[aria-label="You"] or ARIA turn groups like "You (turn 8)"
        () => [...root.querySelectorAll('[aria-label]')].filter(el => {
          if (!el || (el.closest && el.closest('nav, aside, header, form, [role="navigation"]'))) return false;
          const lbl = String((el.getAttribute && el.getAttribute('aria-label')) || '').trim();
          if (!GEMINI_USER_TURN_LABEL_RE.test(lbl)) return false;
          if (/^(?:you|vous|user|utilisateur)$/i.test(lbl)) {
            const tag = String(el.tagName || '').toUpperCase();
            const role = String((el.getAttribute && el.getAttribute('role')) || '').toLowerCase();
            return tag === 'SECTION' || tag === 'ARTICLE' || role === 'group' || role === 'article';
          }
          return true;
        }),
      ];
      for (const fn of strategies) {
        let list = fn().filter(el => el && el.isConnected && !(el.closest && el.closest('#rebound-autocontinue-host, nav, aside, [role="navigation"]')));
        if (list.length > 1) {
          list = list.filter(el => !list.some(other => other !== el && other.contains && other.contains(el)));
        }
        if (list.length) return list;
      }
      return [];
    },
    hasPendingUnansweredUserTurn(doc) {
      const root = doc || document;
      if (this.detectRateLimit(root) || this.detectErrorText(root) || this.findRetryButton(root)) return false;
      const userTurns = this.findUserTurns(root);
      if (!userTurns.length) return false;
      const modelTurns = this.findModelTurns(root);
      if (!modelTurns.length) {
        return !this.findRetryButton(root);
      }
      const lastUser = userTurns[userTurns.length - 1];
      const lastModel = modelTurns[modelTurns.length - 1];
      if (typeof lastModel.compareDocumentPosition === 'function') {
        const pos = lastModel.compareDocumentPosition(lastUser);
        if (pos & 4) return !this.findRetryButton(root);
      } else if (userTurns.length > modelTurns.length) {
        return !this.findRetryButton(root);
      }
      const lastText = this.extractTurnText(lastModel);
      if (!lastText) {
        const hasActions = typeof lastModel.querySelectorAll === 'function' &&
          [...lastModel.querySelectorAll(GEMINI_RESPONSE_ACTIONS_QUERY)].some(isVisible);
        const hasMedia = typeof lastModel.querySelectorAll === 'function' &&
          [...lastModel.querySelectorAll('img, video, audio, canvas')].some(isVisible);
        const hasErr = Boolean(this.detectErrorText(root)) || Boolean(this.detectRateLimit(root));
        if (!hasActions && !hasMedia && !hasErr && !this.findRetryButton(root)) {
          return true;
        }
      }
      return false;
    },
    findComposerZone(doc) {
      const root = doc || document;
      const composer = this.findComposer(root);
      if (!composer) return null;
      const viewH = typeof window !== 'undefined' && Number(window.innerHeight || 0) > 0 ? Number(window.innerHeight) : 0;
      const minimized = typeof document !== 'undefined' &&
        document.hidden &&
        typeof window !== 'undefined' &&
        (window.innerWidth === 0 || window.innerHeight === 0);
      const turnNodes = [
        ...(typeof this.findModelTurns === 'function' ? this.findModelTurns(root) : []),
        ...(typeof this.findUserTurns === 'function' ? this.findUserTurns(root) : []),
      ];
      const isSafeZone = el => {
        if (!el || el === root || el === root.body || el === root.documentElement) return false;
        const tag = String(el.tagName || '').toUpperCase();
        if (tag === 'BODY' || tag === 'HTML' || tag === 'MAIN') return false;
        if (typeof el.contains === 'function' && turnNodes.some(t => t && el.contains(t))) return false;
        if (typeof el.querySelector === 'function') {
          try {
            if (el.querySelector('model-response, [data-testid="model-response"], user-query, [data-testid="user-prompt-bubble"], [id^="user-query-content"], [data-message-author-role], [data-turn-role], [aria-label^="You (turn"], [aria-label^="Gemini (turn"], section[aria-label="You"], section[aria-label="Gemini"]')) {
              return false;
            }
          } catch { /* ignore */ }
        }
        if (!minimized && viewH > 0 && typeof el.getBoundingClientRect === 'function') {
          const r = el.getBoundingClientRect();
          if (r && r.height > viewH * 0.55) return false;
        }
        return true;
      };
      if (composer.closest) {
        // Prefer outer input-container / .input-area-container over inner .input-area so sibling
        // attachment preview trays mounted above the editor are always included in the zone,
        // while refusing any container that swallows conversation turns or >55% of the viewport.
        const outer = composer.closest('input-container, .input-area-container');
        if (outer && isSafeZone(outer)) return outer;
        const inner = composer.closest('.input-area, .bottom-container, form, footer');
        if (inner && isSafeZone(inner)) return inner;
      }
      let cur = composer;
      for (let i = 0; i < 3; i++) {
        const parent = cur && cur.parentElement;
        if (!parent || !isSafeZone(parent)) break;
        cur = parent;
      }
      return cur || composer;
    },
    inspectComposerAttachment(doc) {
      const root = doc || document;
      const none = { attached: false, source: 'none', detail: '' };
      const zone = this.findComposerZone(root);
      if (!zone || typeof zone.querySelectorAll !== 'function') return none;
      const minimized = typeof document !== 'undefined' &&
        document.hidden &&
        typeof window !== 'undefined' &&
        (window.innerWidth === 0 || window.innerHeight === 0);
      const getRect = el => (el && typeof el.getBoundingClientRect === 'function'
        ? el.getBoundingClientRect()
        : { width: 80, height: 32 });
      const hasRealArea = (el, minW = 8, minH = 8) => {
        if (minimized) return true;
        const r = getRect(el);
        return r.width >= minW && r.height >= minH;
      };
      const ignore = el => !el || !isVisible(el) || Boolean(
        el.closest && el.closest(
          '#rebound-autocontinue-host, #gm-neon-dock-wrap, model-response, [data-testid="model-response"], user-query, [data-testid="user-prompt-bubble"], [id^="user-query-content"], bard-avatar, nav, header, aside, [data-message-author-role], [data-turn-role], [aria-label^="You (turn"], [aria-label^="Gemini (turn"], section[aria-label="You"], section[aria-label="Gemini"]'
        )
      );
      const isValidPreviewImg = img => {
        if (!img || ignore(img) || !hasRealArea(img, 24, 24)) return false;
        const src = String((img.getAttribute && img.getAttribute('src')) || img.src || '');
        if (/^data:image\/svg\+xml/i.test(src)) return false;
        const clsAlt = `${img.className || ''} ${(img.getAttribute && img.getAttribute('alt')) || ''}`;
        if (/\b(?:avatar|profile|user-icon|favicon|logo|icon|badge)\b/i.test(clsAlt)) return false;
        return true;
      };

      // 1. Explicit visible remove-attachment buttons inside the composer
      const removeSelectors = [
        'button[aria-label*="Remove file" i]',
        'button[aria-label*="Remove image" i]',
        'button[aria-label*="Remove attachment" i]',
        'button[aria-label*="Remove media" i]',
        'button[aria-label*="Remove video" i]',
        'button[aria-label*="Remove audio" i]',
        'button[aria-label*="Remove uploaded" i]',
        'button[aria-label*="Delete file" i]',
        'button[aria-label*="Delete image" i]',
        'button[aria-label*="Delete attachment" i]',
        'button[aria-label*="Cancel upload" i]',
        'button[aria-label*="Supprimer le fichier" i]',
        'button[aria-label*="Supprimer" i][aria-label*="image" i]',
        'button[aria-label*="Supprimer la pi\u00e8ce jointe" i]',
        'button[aria-label*="Retirer" i][aria-label*="fichier" i]',
        'button[aria-label*="Retirer" i][aria-label*="image" i]',
        'button[aria-label*="Retirer la pi\u00e8ce jointe" i]',
      ];
      const removeMatches = new Set();
      let firstRemoveLbl = '';
      for (const sel of removeSelectors) {
        for (const n of [...zone.querySelectorAll(sel)]) {
          if (!ignore(n) && hasRealArea(n, 8, 8)) {
            if (!removeMatches.has(n)) {
              removeMatches.add(n);
              if (!firstRemoveLbl) {
                firstRemoveLbl = String((n.getAttribute && n.getAttribute('aria-label')) || cleanButtonLabel(n) || 'Remove attachment').trim();
              }
            }
          }
        }
      }
      if (removeMatches.size > 0) {
        const detail = removeMatches.size > 1
          ? `${removeMatches.size} attachments`
          : firstRemoveLbl.slice(0, 64);
        return { attached: true, source: 'remove_button', count: removeMatches.size, detail };
      }

      // 2. Positive proof: visible non-icon staged image/video previews (blob: or raster data:image/)
      const mediaMatches = new Set();
      let firstMediaDetail = '';
      for (const sel of ['img[src^="blob:"]', 'img[src^="data:image/"]', 'video[src^="blob:"]']) {
        for (const media of [...zone.querySelectorAll(sel)]) {
          if (media.tagName === 'VIDEO') {
            if (!ignore(media) && hasRealArea(media, 24, 24)) {
              mediaMatches.add(media);
              if (!firstMediaDetail) firstMediaDetail = 'staged video preview';
            }
          } else if (isValidPreviewImg(media)) {
            mediaMatches.add(media);
            if (!firstMediaDetail) {
              const alt = String((media.getAttribute && media.getAttribute('alt')) || '').trim();
              firstMediaDetail = alt ? `image: ${alt.slice(0, 48)}` : 'staged image preview';
            }
          }
        }
      }
      if (mediaMatches.size > 0) {
        const detail = mediaMatches.size > 1
          ? `${mediaMatches.size} staged previews`
          : firstMediaDetail;
        return { attached: true, source: 'preview_media', count: mediaMatches.size, detail };
      }

      // 3. Preview/chip containers: must have real non-zero area AND actual attachment content
      // (ignores permanently mounted empty Angular shells like <uploader-file-preview> or 600x0 wrappers).
      const containerSelectors = [
        'uploader-file-preview',
        'uploader-file-preview-list',
        'file-preview',
        'image-preview',
        'xap-file-preview',
        'xap-file-upload-preview',
        '[data-test-id*="file-preview" i]',
        '[data-test-id*="attachment-preview" i]',
        '[data-test-id*="attachment-chip" i]',
        '[data-test-id*="file-chip" i]',
        '[data-test-id*="image-preview" i]',
        '[data-test-id*="uploaded-file" i]',
        '[class*="file-preview"]',
        '[class*="upload-preview"]',
        '[class*="attachment-preview"]',
        '[class*="attachment-chip"]',
        '[class*="file-chip"]',
        '[class*="image-preview"]',
      ];
      const composerEl = this.findComposer(root);
      const filenameOrSizeRe = /(?:\b[^\s/\\]{1,80}\.(?:png|jpe?g|webp|gif|bmp|svg|ico|pdf|txt|md|csv|json|xml|ya?ml|zip|tar|gz|7z|mp4|mov|webm|mkv|mp3|wav|ogg|m4a|flac|docx?|xlsx?|pptx?|py|js|ts|tsx|jsx|rs|go|java|c|cpp|h|html|css|sh|ps1|log)\b|\b\d+(?:[.,]\d+)?\s*(?:kb|mb|gb|ko|mo|go|bytes|octets)\b)/i;
      const nonRemoveActionRe = /\b(?:add|add_2|upload|attach|attach_file|image|photo|mic|send|expand_more|keyboard_arrow_down|ajouter|importer|joindre)\b/i;
      const positiveRemoveBtnRe = /(?:^(?:remove|delete|close|clear|cancel|dismiss|supprimer|retirer|effacer|fermer|annuler|\u00d7|\u2715|x)$|\b(?:remove|delete|cancel\s+upload|supprimer|retirer|effacer|annuler)\b)/i;

      for (const sel of containerSelectors) {
        for (const n of [...zone.querySelectorAll(sel)]) {
          if (ignore(n) || !hasRealArea(n, 16, 16)) continue;
          if (composerEl && (n === composerEl || (typeof n.contains === 'function' && n.contains(composerEl)))) continue;
          if (typeof n.querySelectorAll === 'function') {
            const validImg = [...n.querySelectorAll('img')].find(isValidPreviewImg);
            if (validImg) {
              return { attached: true, source: 'preview_media', detail: 'staged preview image' };
            }
            const progress = [...n.querySelectorAll('[role="progressbar"], mat-progress-spinner, mat-progress-bar')].find(
              p => !ignore(p) && hasRealArea(p, 8, 4)
            );
            if (progress) {
              return { attached: true, source: 'upload_progress', detail: 'uploading attachment' };
            }
            const removeBtn = [...n.querySelectorAll('button')].find(b => {
              if (ignore(b) || !hasRealArea(b, 8, 8)) return false;
              const rawLbl = `${(b.getAttribute && b.getAttribute('aria-label')) || ''} ${cleanButtonLabel(b)}`.replace(/\s+/g, ' ').trim();
              if (!rawLbl || nonRemoveActionRe.test(rawLbl)) return false;
              const ascii = rawLbl.normalize ? rawLbl.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : rawLbl;
              if (positiveRemoveBtnRe.test(ascii)) return true;
              const ico = b.querySelector && b.querySelector('mat-icon, .google-symbols, .material-symbols-outlined, .material-icons');
              const icoTxt = ico ? String(ico.textContent || '').trim().toLowerCase() : '';
              return icoTxt === 'close' || icoTxt === 'cancel' || icoTxt === 'delete';
            });
            if (removeBtn) {
              const chipTxt = cleanEditorText(n.textContent || '').slice(0, 48);
              return { attached: true, source: 'attachment_chip', detail: chipTxt || 'attachment chip' };
            }
          }
          let txt = cleanEditorText(n.textContent || '');
          if (txt && typeof n.cloneNode === 'function') {
            try {
              const cl = n.cloneNode(true);
              if (typeof cl.querySelectorAll === 'function') {
                cl.querySelectorAll('mat-icon, .google-symbols, .material-symbols-outlined, .material-icons, .cdk-visually-hidden, .sr-only').forEach(el => el.remove());
              }
              txt = cleanEditorText(cl.textContent || '');
            } catch { /* ignore */ }
          }
          if (txt && filenameOrSizeRe.test(txt) && hasRealArea(n, 24, 16)) {
            return { attached: true, source: 'attachment_chip', detail: txt.slice(0, 56) };
          }
        }
      }
      return none;
    },
    hasComposerAttachment(doc) {
      return Boolean(this.inspectComposerAttachment(doc).attached);
    },
    extractTurnText(turnEl) {
      if (!turnEl) return '';
      if (typeof turnEl.cloneNode === 'function') {
        const clone = turnEl.cloneNode(true);
        if (typeof clone.querySelectorAll === 'function') {
          clone.querySelectorAll(GEMINI_CHROME_STRIP).forEach(n => n.remove());
          restoreDomReboundCallTags(clone);
        wrapDomCodeProtocolTags(clone);
          clone.querySelectorAll('br').forEach(br => br.replaceWith('\n'));
        }
        const direct = (clone.textContent || '').trim();
        if (direct) return direct;
      }
      // Fallback 1: dedicated Gemini response content containers (protects against outer wrapper chrome classes)
      if (typeof turnEl.querySelectorAll === 'function') {
        const contentNodes = [...turnEl.querySelectorAll(
          'message-content, .model-response-text, .markdown, .response-content, structured-content-container'
        )];
        const parts = [];
        for (const node of contentNodes) {
          if (contentNodes.some(other => other !== node && other.contains && other.contains(node))) continue;
          if (typeof node.cloneNode === 'function') {
            const c = node.cloneNode(true);
            if (typeof c.querySelectorAll === 'function') {
              c.querySelectorAll(GEMINI_CONTENT_CHROME_STRIP).forEach(n => n.remove());
              wrapDomCodeProtocolTags(c);
              c.querySelectorAll('br').forEach(br => br.replaceWith('\n'));
            }
            const t = (c.textContent || '').trim();
            if (t) parts.push(t);
          }
        }
        if (parts.length) return parts.join('\n').trim();
      }
      // Fallback 2: traverse open shadowRoot trees (cloneNode does not clone shadow DOM)
      const shadowTxt = collectNodeTextWithShadow(turnEl, GEMINI_CHROME_STRIP).trim();
      if (shadowTxt) return shadowTxt;
      // Fallback 3: rendered innerText if present
      if (typeof turnEl.innerText === 'string' && turnEl.innerText.trim()) {
        return turnEl.innerText.trim();
      }
      return '';
    },
    findContinueButton(doc) {
      const root = doc || document;
      const turns = this.findModelTurns(root);
      const lastTurn = turns.length ? turns[turns.length - 1] : null;
      const excluded = '#rebound-autocontinue-host, #gm-neon-dock-wrap, [role="dialog"], mat-dialog-container, [class*="consent"], [class*="cookie"], nav, header, aside';
      const isInEarlierTurn = el => isGeminiTurnAncestor(el, turns, lastTurn);
      const scopes = [];
      if (lastTurn) {
        scopes.push(lastTurn);
        if (lastTurn.parentElement) scopes.push(lastTurn.parentElement);
      }
      const composer = this.findComposer(root);
      const composerWrap = composer && composer.closest ? composer.closest('form, footer, .input-area, .bottom-container, [class*="input-area"]') : null;
      if (composerWrap) scopes.push(composerWrap);
      if (!scopes.length) scopes.push(root);
      const seen = new Set();
      for (const scope of scopes) {
        const btns = [...scope.querySelectorAll('button:not([disabled])')].filter(isVisible);
        for (const b of btns) {
          if (seen.has(b)) continue;
          seen.add(b);
          if (b.closest(excluded) || b.getAttribute('aria-disabled') === 'true' || isInEarlierTurn(b)) continue;
          const txt = cleanButtonLabel(b);
          const ascii = txt.normalize ? txt.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : txt;
          if (/^(continue|continuer|continue generating|continuer la generation)$/i.test(ascii)) {
            return b;
          }
        }
      }
      return null;
    },
    findConfirmButton(doc) {
      const root = doc || document;
      const turns = this.findModelTurns(root);
      const lastTurn = turns.length ? turns[turns.length - 1] : null;
      const excluded = '#rebound-autocontinue-host, #gm-neon-dock-wrap, [role="dialog"], [role="alertdialog"], [role="toolbar"], mat-dialog-container, [class*="feedback"], [class*="rating"], [class*="thumbs"], [class*="consent"], [class*="cookie"], nav, header, aside, message-actions';
      const isInEarlierTurn = el => isGeminiTurnAncestor(el, turns, lastTurn);
      const scopes = [];
      const pushScope = (el, inTurnScope) => {
        if (!el || typeof el.querySelectorAll !== 'function') return;
        if (scopes.some(s => s.el === el)) return;
        scopes.push({ el, inTurnScope: Boolean(inTurnScope) });
      };
      if (lastTurn) {
        pushScope(lastTurn, true);
        if (lastTurn.nextElementSibling) pushScope(lastTurn.nextElementSibling, true);
        if (lastTurn.parentElement) {
          pushScope(lastTurn.parentElement, true);
          if (lastTurn.parentElement.nextElementSibling) pushScope(lastTurn.parentElement.nextElementSibling, true);
        }
      }
      const composerZone = typeof this.findComposerZone === 'function' ? this.findComposerZone(root) : null;
      if (composerZone) {
        pushScope(composerZone, false);
        if (composerZone.previousElementSibling) pushScope(composerZone.previousElementSibling, Boolean(lastTurn));
      }
      const composer = this.findComposer(root);
      const composerWrap = composer && composer.closest ? composer.closest('form, footer, .input-area, .bottom-container, [class*="input-area"]') : null;
      if (composerWrap) pushScope(composerWrap, false);
      if (!scopes.length) pushScope(root, false);
      const isAfterLastTurn = el => {
        if (!lastTurn || !el || el === lastTurn) return false;
        if (typeof lastTurn.contains === 'function' && lastTurn.contains(el)) return true;
        if (typeof lastTurn.compareDocumentPosition === 'function') {
          try {
            return Boolean(lastTurn.compareDocumentPosition(el) & 4);
          } catch {
            return false;
          }
        }
        return false;
      };
      const seen = new Set();
      for (const { el: scope, inTurnScope } of scopes) {
        const btns = [...scope.querySelectorAll('button:not([disabled]), [role="button"]:not([aria-disabled="true"])')].filter(isVisible);
        for (const b of btns) {
          if (seen.has(b)) continue;
          seen.add(b);
          if (b.closest && b.closest(excluded)) continue;
          if (b.getAttribute && b.getAttribute('aria-disabled') === 'true') continue;
          if (isInEarlierTurn(b)) continue;
          const lbl = cleanButtonLabel(b);
          const allowBareYes = (inTurnScope || isAfterLastTurn(b)) && !hasNegativeSiblingButton(b);
          if (isConfirmButtonLabel(lbl, allowBareYes)) {
            return b;
          }
        }
      }
      return null;
    },
    findAllowButton(doc, opts) {
      const root = doc || document;
      const turns = this.findModelTurns(root);
      const lastTurn = turns.length ? turns[turns.length - 1] : null;
      const excluded = '#rebound-autocontinue-host, #gm-neon-dock-wrap, [class*="feedback"], [class*="rating"], [class*="thumbs"], [class*="consent"], [class*="cookie"], [id*="consent"], [id*="cookie"], nav, header, aside, message-actions, pre, code';
      const isInEarlierTurn = el => isGeminiTurnAncestor(el, turns, lastTurn);
      const scopes = [];
      // 1. Active dialogs / Material overlays (tool-call approval modals)
      const dialogs = [...root.querySelectorAll('[role="dialog"], [role="alertdialog"], mat-dialog-container, .cdk-overlay-pane')].filter(el => {
        if (!el || el.closest('#rebound-autocontinue-host') || !isVisible(el)) return false;
        return !isNonToolPermissionContext((el.textContent || '').slice(0, 700));
      });
      for (const dlg of dialogs) scopes.push(dlg);
      // 2. Latest model turn & its container (inline MCP tool approval cards)
      if (lastTurn) {
        scopes.push(lastTurn);
        if (lastTurn.parentElement) scopes.push(lastTurn.parentElement);
      }
      // 3. Composer area (bottom permission bar)
      const composer = this.findComposer(root);
      const composerWrap = composer && composer.closest ? composer.closest('form, footer, .input-area, .bottom-container, [class*="input-area"]') : null;
      if (composerWrap) scopes.push(composerWrap);
      // Do NOT fall back to <main> or document root to avoid auto-clicking unrelated page buttons.
      if (!scopes.length) return null;

      const seen = new Set();
      let bestBtn = null;
      let bestScore = 0;
      for (const scope of scopes) {
        const btns = [...scope.querySelectorAll('button:not([disabled]), [role="button"]:not([aria-disabled="true"])')].filter(isVisible);
        for (const b of btns) {
          if (seen.has(b)) continue;
          seen.add(b);
          if (b.closest(excluded) || b.getAttribute('aria-disabled') === 'true' || isInEarlierTurn(b)) continue;
          const card = b.closest('[role="dialog"], [role="alertdialog"], mat-dialog-container, .cdk-overlay-pane, [class*="permission"], [class*="approval"], [class*="confirm"], [class*="tool"], [class*="card"], form, section') || b.parentElement;
          const ctxText = card ? String(card.textContent || '').slice(0, 700) : '';
          if (isNonToolPermissionContext(ctxText)) continue;
          const score = scoreAllowButton(b, ctxText, opts);
          if (score > bestScore) {
            bestScore = score;
            bestBtn = b;
          }
        }
      }
      return bestBtn;
    },
    findRetryButton(doc) {
      return findErrorScopedRetryButton(doc || document, this, {
        excludedTurnSelector: 'user-query, .user-query-container',
      });
    },
    detectErrorText(doc) {
      const root = doc || document;
      const modelTurns = this.findModelTurns(root);
      const userTurns = this.findUserTurns(root);
      const inTurn = el => Boolean(
        el && (
          (el.closest && el.closest('#rebound-autocontinue-host, #gm-neon-dock-wrap, model-response, [data-testid="model-response"], [data-test-id="model-response"], user-query, [data-testid="user-prompt-bubble"], message-content, .model-response-text, .response-content')) ||
          modelTurns.some(t => t && (t === el || (typeof t.contains === 'function' && t.contains(el)))) ||
          userTurns.some(t => t && (t === el || (typeof t.contains === 'function' && t.contains(el))))
        )
      );
      const selectors = [
        '.error-message',
        '[role="alert"]',
        'snack-bar-container',
        '.response-error',
        '[class*="error-banner"]',
      ];
      for (const sel of selectors) {
        for (const el of root.querySelectorAll(sel)) {
          if (inTurn(el)) continue;
          if (!isVisible(el)) continue;
          const txt = String(el.textContent || '').replace(/\s+/g, ' ').trim();
          if (txt && txt.length <= 260 && isRetryableErrorText(txt)) return txt;
        }
      }
      return '';
    },
    detectAccountRisk(doc, nowMs) {
      return detectAccountRiskInDoc(doc || document, 'model-response, user-query, message-content, .model-response-text, .response-content', nowMs, this);
    },
    detectRateLimit(doc, nowMs) {
      const root = doc || document;
      const modelTurns = this.findModelTurns(root);
      const userTurns = this.findUserTurns(root);
      const inTurn = el => Boolean(
        el && (
          (el.closest && el.closest('model-response, user-query, message-content, .model-response-text, .response-content, #rebound-autocontinue-host')) ||
          modelTurns.some(t => t && (t === el || (typeof t.contains === 'function' && t.contains(el)))) ||
          userTurns.some(t => t && (t === el || (typeof t.contains === 'function' && t.contains(el))))
        )
      );
      const containsTurn = el => Boolean(
        el && (
          modelTurns.some(t => t && (t === el || (typeof el.contains === 'function' && el.contains(t)))) ||
          userTurns.some(t => t && (t === el || (typeof el.contains === 'function' && el.contains(t))))
        )
      );
      const tryEl = el => {
        if (!el || inTurn(el) || containsTurn(el) || holdsDraft(el) || !isVisible(el)) return null;
        const raw = (typeof el.innerText === 'string' && el.innerText.trim()) ? el.innerText : el.textContent;
        const txt = String(raw || '').replace(/\s+/g, ' ').trim();
        if (!txt || txt.length > 320) return null;
        return parseRateLimitBanner(txt, nowMs) || parseFrequencyThrottle(txt, { nowMs });
      };
      let fallbackHit = null;
      const considerEl = el => {
        const hit = tryEl(el);
        if (!hit) return null;
        if (hit.waitSeconds > 0 || hit.isFrequencyThrottle) return hit;
        // Partial match (e.g. inner <span>Limit reached</span>): climb up to 2 enclosing banner containers
        // to capture the sibling reset clock ("Resets at HH:MM") before settling for a timeless fallback.
        let p = el && el.parentElement;
        for (let depth = 0; depth < 2 && p; depth += 1, p = p.parentElement) {
          const parentHit = tryEl(p);
          if (parentHit && (parentHit.waitSeconds > 0 || parentHit.isFrequencyThrottle)) {
            return parentHit;
          }
        }
        if (!fallbackHit) fallbackHit = hit;
        return null;
      };
      // 1. Check compact elements near the composer (Angular AND React/Base UI where the banner sits above <form>)
      const composer = this.findComposer(root);
      const composerZone = typeof this.findComposerZone === 'function' ? this.findComposerZone(root) : null;
      const wrap = composer && composer.closest
        ? composer.closest('input-container, .input-area-container, .input-area, .bottom-container, form, footer')
        : null;
      const scanRoots = [];
      const addScanRoot = node => {
        if (!node || typeof node.querySelectorAll !== 'function' || inTurn(node) || containsTurn(node)) return;
        if (!scanRoots.includes(node)) scanRoots.push(node);
      };
      addScanRoot(composerZone);
      addScanRoot(wrap);
      if (composerZone && composerZone.previousElementSibling) addScanRoot(composerZone.previousElementSibling);
      if (composerZone && composerZone.parentElement && composerZone.parentElement !== root.body) {
        addScanRoot(composerZone.parentElement);
      }
      if (wrap && wrap.parentElement && wrap.parentElement !== root.body) {
        addScanRoot(wrap.parentElement);
      }
      for (const sc of scanRoots) {
        const selfHit = considerEl(sc);
        if (selfHit) return selfHit;
        for (const el of sc.querySelectorAll('div, p, span, section, aside, [role="alert"], [role="status"]')) {
          const hit = considerEl(el);
          if (hit) return hit;
        }
      }
      // 2. Fallback: global banners / alerts / toasts outside conversation turns
      const bannerSelectors = [
        '[role="alert"]',
        '[role="status"]',
        'snack-bar-container',
        '[class*="toast" i]',
        '[class*="limit"]',
        '[class*="quota"]',
        '[class*="banner"]',
        '[class*="upsell"]',
      ];
      for (const sel of bannerSelectors) {
        for (const el of root.querySelectorAll(sel)) {
          const hit = considerEl(el);
          if (hit) return hit;
        }
      }
      if (fallbackHit) return fallbackHit;
      const lastM = modelTurns.length ? modelTurns[modelTurns.length - 1] : null;
      if (lastM) {
        const lt = this.extractTurnText(lastM);
        if (lt && lt.length <= 260) {
          const hit = parseTurnFrequencyThrottle(lt, { nowMs });
          if (hit) return hit;
        }
      }
      return null;
    },
    detectModelDowngrade(doc) {
      const root = doc || document;
      const modelTurns = this.findModelTurns(root);
      const userTurns = this.findUserTurns(root);
      const inTurn = el => Boolean(
        el && (
          (el.closest && el.closest('model-response, user-query, message-content, .model-response-text, .response-content, #rebound-autocontinue-host')) ||
          modelTurns.some(t => t && (t === el || (typeof t.contains === 'function' && t.contains(el)))) ||
          userTurns.some(t => t && (t === el || (typeof t.contains === 'function' && t.contains(el))))
        )
      );
      const tryEl = el => {
        if (!el || inTurn(el) || !isVisible(el)) return null;
        const txt = String(el.textContent || '').replace(/\s+/g, ' ').trim();
        if (!txt || txt.length > 360) return null;
        return parseModelDowngradeBanner(txt);
      };
      const composer = this.findComposer(root);
      const wrap = composer && composer.closest
        ? composer.closest('input-container, .input-area-container, .input-area, .bottom-container, form, footer')
        : null;
      if (wrap) {
        for (const el of wrap.querySelectorAll('div, p, span, section, aside, [role="alert"], [role="status"]')) {
          const hit = tryEl(el);
          if (hit) return hit;
        }
      }
      const bannerSelectors = [
        '[role="alert"]',
        '[role="status"]',
        'snack-bar-container',
        '[class*="limit"]',
        '[class*="quota"]',
        '[class*="banner"]',
        '[class*="upsell"]',
        '[class*="model"]',
      ];
      for (const sel of bannerSelectors) {
        for (const el of root.querySelectorAll(sel)) {
          const hit = tryEl(el);
          if (hit) return hit;
        }
      }
      return null;
    },
    detectConversationTitle(doc) {
      const root = doc || document;
      const key = getChatConversationKey(typeof location !== 'undefined' ? location.href : '');
      const candidates = [];
      if (key) {
        const activeLinks = root.querySelectorAll(
          `a[href*="${key}"], [aria-current="page"], .conversation.selected, .conversation-title`
        );
        for (const el of activeLinks) {
          if (el.closest('#rebound-autocontinue-host')) continue;
          const t = String(el.textContent || '').replace(/\s+/g, ' ').trim();
          if (t && t.length >= 2 && t.length <= 120 && !/^(google\s+)?gemini$/i.test(t)) {
            candidates.push(t);
          }
        }
      }
      const docTitle = String((root && root.title) || '').replace(/\s*[-|·]\s*(?:Google\s+)?Gemini\s*$/i, '').trim();
      if (docTitle && !/^(google\s+)?gemini$/i.test(docTitle)) {
        candidates.push(docTitle);
      }
      return candidates[0] || '';
    },
    detectConnectorHints(doc) {
      const root = doc || document;
      const hints = [];
      const seenNodes = new Set();
      const userTurns = this.findUserTurns(root);
      const modelTurns = this.findModelTurns(root);
      const firstUser = userTurns.length ? [userTurns[0]] : [];
      const nodes = [
        ...firstUser,
        ...userTurns.slice(-4),
        ...modelTurns.slice(-4),
        ...root.querySelectorAll(
          '[class*="tool"], [class*="connector"], [class*="mcp"], [data-test-id*="tool" i], [data-testid*="tool" i], model-response, [data-testid="model-response"], [data-testid="user-prompt-bubble"]'
        ),
      ];
      let checked = 0;
      for (const el of nodes) {
        if (checked > 90) break;
        if (
          !el ||
          seenNodes.has(el) ||
          (el.closest && el.closest('#rebound-autocontinue-host, #gm-neon-dock-wrap, nav, aside, [role="navigation"], script, style'))
        ) {
          continue;
        }
        seenNodes.add(el);
        checked += 1;
        const txt = String(el.textContent || '');
        const matches = txt.match(/(?:@Rebound[- ]Mcp\/[A-Za-z0-9_.-]+|Connecting to Rebound Mcp\/[A-Za-z0-9_.-]+|\bRebound Mcp\/[A-Za-z0-9_.-]+)/gi);
        if (matches) {
          for (const m of matches) {
            const clean = m.replace(/\.+$/, '').trim();
            if (clean && !hints.includes(clean)) hints.push(clean);
          }
        }
      }
      return hints.slice(-6).join(' ');
    },
    findComposer(doc) {
      const root = doc || document;
      const excluded = '#rebound-autocontinue-host, #gm-neon-dock-wrap, model-response, [data-testid="model-response"], user-query, [data-testid="user-prompt-bubble"], [id^="user-query-content"], [data-message-author-role], [data-turn-role], [aria-label^="You (turn"], [aria-label^="Gemini (turn"], section[aria-label="You"], section[aria-label="Gemini"], [role="dialog"], [role="alertdialog"], mat-dialog-container, nav, aside, header';
      const selectors = [
        'rich-textarea .ql-editor[contenteditable="true"]',
        '.ql-editor[contenteditable="true"][role="textbox"]',
        '[contenteditable="true"][aria-label*="prompt" i]',
        '[contenteditable="true"][aria-label*="Gemini" i]',
        '[contenteditable="true"][aria-label*="Ask" i]',
        'div[contenteditable="true"][role="textbox"]',
        '[role="textbox"][contenteditable="true"]',
        'textarea[aria-label*="Gemini" i]',
        'textarea[aria-label*="prompt" i]',
        'textarea[aria-label*="Ask" i]',
        'textarea[placeholder*="Gemini" i]',
      ];
      const candidates = [];
      const seen = new Set();
      for (let prio = 0; prio < selectors.length; prio++) {
        for (const e of [...root.querySelectorAll(selectors[prio])]) {
          if (!e || seen.has(e)) continue;
          if (e.closest && e.closest(excluded)) continue;
          if (!isVisible(e)) continue;
          seen.add(e);
          let score = (selectors.length - prio) * 2;
          const lbl = typeof e.getAttribute === 'function'
            ? `${e.getAttribute('aria-label') || ''} ${e.getAttribute('aria-placeholder') || ''} ${e.getAttribute('data-placeholder') || ''} ${e.getAttribute('placeholder') || ''}`
            : '';
          if (/\b(?:gemini|prompt|ask|demander)\b/i.test(lbl)) score += 6;
          const bottom = typeof e.getBoundingClientRect === 'function' ? Number((e.getBoundingClientRect() || {}).bottom || 0) : 0;
          candidates.push({ el: e, score, bottom });
        }
      }
      if (!candidates.length) return null;
      if (candidates.length === 1) return candidates[0].el;
      candidates.sort((a, b) => (b.score - a.score) || (b.bottom - a.bottom));
      return candidates[0].el;
    },
    getComposerSendState(doc) {
      const root = doc || document;
      if (this.isGenerating(root)) return 'unknown';
      if (this.findSendButton(root)) return 'enabled';
      const zone = this.findComposerZone(root) || root;
      if (!zone || typeof zone.querySelectorAll !== 'function') return 'unknown';
      const isStopLike = b => {
        if (!b) return false;
        if (b.classList && (b.classList.contains('stop') || b.classList.contains('stop-button'))) return true;
        const lbl = `${(b.getAttribute && b.getAttribute('aria-label')) || ''} ${cleanButtonLabel(b)}`;
        const ascii = lbl.normalize ? lbl.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : lbl;
        return /\b(stop|arret|arreter|interrompre|feedback|commentaire|signaler)\b/i.test(ascii);
      };
      const disabledSendSelectors = [
        'button.send-button[disabled]',
        'button.send-button[aria-disabled="true"]',
        'button[type="submit"][disabled]',
        'button[type="submit"][aria-disabled="true"]',
        'button[data-testid*="send" i][disabled]',
        'button[data-testid*="send" i][aria-disabled="true"]',
        'button[data-test-id*="send" i][disabled]',
        'button[data-test-id*="send" i][aria-disabled="true"]',
        'button[aria-label*="Send message" i][disabled]',
        'button[aria-label*="Send message" i][aria-disabled="true"]',
        'button[aria-label*="Send prompt" i][disabled]',
        'button[aria-label*="Send prompt" i][aria-disabled="true"]',
        'button[aria-label*="Send" i][disabled]',
        'button[aria-label*="Send" i][aria-disabled="true"]',
        'button[aria-label*="Envoyer" i][disabled]',
        'button[aria-label*="Envoyer" i][aria-disabled="true"]',
        'button[aria-label="Send" i][disabled]',
        'button[aria-label="Send" i][aria-disabled="true"]',
      ];
      for (const sel of disabledSendSelectors) {
        for (const b of [...zone.querySelectorAll(sel)]) {
          if (b && !(b.closest && b.closest('#rebound-autocontinue-host, #gm-neon-dock-wrap')) && isVisible(b) && !isStopLike(b)) {
            return 'disabled';
          }
        }
      }
      const micSelectors = [
        'button[aria-label*="Microphone" i]',
        'button[aria-label*="Use microphone" i]',
        'button[aria-label*="Voice" i]',
        'button[aria-label*="Dictat" i]',
        'button[aria-label*="Dict\u00e9e" i]',
        'button[title*="Dictat" i]',
        'button[aria-label*="Micro" i]',
        'button[aria-label*="Gemini Live" i]',
        'button[data-test-id*="speech" i]',
        'mat-icon[fonticon="mic"]',
        'mat-icon[data-mat-icon-name="mic"]',
      ];
      for (const sel of micSelectors) {
        for (const n of [...zone.querySelectorAll(sel)]) {
          const b = n && n.tagName === 'BUTTON' ? n : (n && n.closest ? n.closest('button') : null);
          if (b && !(b.closest && b.closest('#rebound-autocontinue-host, #gm-neon-dock-wrap')) && isVisible(b)) {
            return 'mic_only';
          }
        }
      }
      return 'unknown';
    },
    findSendButton(doc) {
      const root = doc || document;
      const isStopLike = b => {
        if (!b) return false;
        if (b.classList && (b.classList.contains('stop') || b.classList.contains('stop-button'))) return true;
        const lbl = `${(b.getAttribute && b.getAttribute('aria-label')) || ''} ${(b.getAttribute && b.getAttribute('title')) || ''} ${cleanButtonLabel(b)}`;
        const ascii = lbl.normalize ? lbl.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : lbl;
        if (/\b(stop|arret|arreter|interrompre|feedback|commentaire|signaler|share|partager)\b/i.test(ascii)) return true;
        if (b.querySelector && b.querySelector('.stop-icon, [class*="stop-icon"], mat-icon[fonticon="stop"], mat-icon[data-mat-icon-name="stop"]')) return true;
        const ico = b.querySelector && b.querySelector('mat-icon, .google-symbols, .material-symbols-outlined, .material-symbols-rounded');
        if (ico && /^stop(_circle)?$/i.test(String(ico.textContent || '').trim())) return true;
        return false;
      };
      const isValidSendBtn = b => Boolean(
        b &&
        !(b.closest && b.closest('#rebound-autocontinue-host, #gm-neon-dock-wrap, nav, aside, header, [role="navigation"], model-response, [data-testid="model-response"], user-query, [data-testid="user-prompt-bubble"]')) &&
        isVisible(b) &&
        !b.disabled &&
        !(b.getAttribute && b.getAttribute('aria-disabled') === 'true') &&
        !(b.getAttribute && (b.getAttribute('aria-haspopup') === 'menu' || b.getAttribute('aria-pressed') !== null)) &&
        !isStopLike(b)
      );
      const selectors = [
        'button.send-button:not([disabled])',
        'button[data-testid*="send" i]:not([disabled])',
        'button[data-test-id*="send" i]:not([disabled])',
        'button[aria-label*="Send message" i]:not([disabled])',
        'button[aria-label*="Send prompt" i]:not([disabled])',
        'button[aria-label*="Envoyer" i]:not([disabled])',
        'button[aria-label="Send" i]:not([disabled])',
        'button[aria-label*="Send" i]:not([disabled])',
        'button[aria-label*="Submit" i]:not([disabled])',
        'button[title*="Send" i]:not([disabled])',
        'button[title*="Envoyer" i]:not([disabled])',
      ];
      const composerZone = typeof this.findComposerZone === 'function' ? this.findComposerZone(root) : null;
      const searchRoots = composerZone && typeof composerZone.querySelectorAll === 'function'
        ? [composerZone, root]
        : [root];
      for (const scope of searchRoots) {
        for (const sel of selectors) {
          const btn = [...scope.querySelectorAll(sel)].find(isValidSendBtn);
          if (btn) return btn;
        }
      }
      const sendIcons = root.querySelectorAll(
        'mat-icon[fonticon="send"], mat-icon[data-mat-icon-name="send"], mat-icon[fonticon="arrow_upward"], mat-icon, .google-symbols, .material-symbols-outlined, .material-symbols-rounded, button span[aria-hidden="true"]'
      );
      for (const ico of sendIcons) {
        const isExplicitAttr = typeof ico.getAttribute === 'function' &&
          /^(?:send|arrow_upward|north)$/i.test(String(ico.getAttribute('fonticon') || ico.getAttribute('data-mat-icon-name') || '').trim());
        const icoTxt = String(ico.textContent || '').trim().toLowerCase();
        if (!isExplicitAttr && icoTxt !== 'send' && icoTxt !== 'arrow_upward' && icoTxt !== 'north') continue;
        const btn = ico.closest ? ico.closest('button:not([disabled])') : null;
        if (isValidSendBtn(btn)) return btn;
      }
      // React / Base UI Gemini Web fallback: locate submit / icon-only arrow-up send button inside the composer zone.
      if (composerZone && typeof composerZone.querySelectorAll === 'function') {
        const submitBtn = [...composerZone.querySelectorAll('button[type="submit"]:not([disabled])')].find(isValidSendBtn);
        if (submitBtn) return submitBtn;
        const comp = typeof this.findComposer === 'function' ? this.findComposer(root) : null;
        const hasContent = Boolean(
          (comp && getEditableText(comp)) ||
          (typeof this.hasComposerAttachment === 'function' && this.hasComposerAttachment(root))
        );
        if (hasContent) {
          const nonSendRe = /\b(mic|microphone|voice|dictat\w*|dictee|speech|live|audio|upload|attach|input menu|tools|model|selected model|canvas|research|deep|expand|collapse|fullscreen|maximize|minimize|resize|remove|delete|close|cancel|clear|copy|edit|menu|settings|options|ajouter|importer|joindre|micro|voix|agrandir|reduire|supprimer|retirer|fermer|annuler|copier|modifier|modele|outils)\b/i;
          const zoneBtns = [...composerZone.querySelectorAll('button:not([disabled])')].filter(b => {
            if (!isValidSendBtn(b)) return false;
            if (b.getAttribute && (b.getAttribute('aria-haspopup') || b.getAttribute('aria-expanded') !== null || b.getAttribute('aria-pressed') !== null)) return false;
            const meta = `${(b.getAttribute && b.getAttribute('aria-label')) || ''} ${(b.getAttribute && b.getAttribute('title')) || ''} ${(b.getAttribute && b.getAttribute('data-testid')) || ''} ${(b.getAttribute && b.getAttribute('data-test-id')) || ''} ${cleanButtonLabel(b)}`;
            const ascii = meta.normalize ? meta.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : meta;
            if (nonSendRe.test(ascii)) return false;
            const visibleTxt = cleanButtonLabel(b);
            if (visibleTxt.length > 16) return false;
            // React/Base UI (StyleX) renders icon ligatures in <span aria-hidden="true"> (no <svg> or <mat-icon>).
            const hasGraphic = Boolean(
              b.querySelector &&
              b.querySelector('svg, mat-icon, .google-symbols, .material-symbols-outlined, .material-symbols-rounded, span[aria-hidden="true"]')
            );
            if (!hasGraphic && !/^(send|submit|envoyer|ask)$/i.test(visibleTxt)) return false;
            return true;
          });
          if (zoneBtns.length) {
            // Prefer the rightmost bottom-row button inside the composer (standard React/Base UI blue ↑ Send button).
            zoneBtns.sort((a, b) => {
              const ra = typeof a.getBoundingClientRect === 'function' ? (a.getBoundingClientRect() || {}) : {};
              const rb = typeof b.getBoundingClientRect === 'function' ? (b.getBoundingClientRect() || {}) : {};
              const bottomDiff = Number(rb.bottom || 0) - Number(ra.bottom || 0);
              if (Math.abs(bottomDiff) > 20) return bottomDiff;
              return Number(rb.right || 0) - Number(ra.right || 0);
            });
            return zoneBtns[0];
          }
        }
      }
      return null;
    },
    async attachFiles(doc, items) {
      const root = doc || document;
      if (!Array.isArray(items) || !items.length) return { attached: 0, via: '' };
      const composer = this.findComposer(root);
      if (!composer) return { attached: 0, via: '', error: 'Chat composer not found' };
      const files = items.map(base64ToFile);
      const zone = (composer.closest && composer.closest('input-container, .input-area-container, .input-area, .bottom-container, form, footer'))
        || (composer.parentElement && composer.parentElement.parentElement)
        || composer.parentElement
        || composer;
      let changed = false;
      const obs = typeof MutationObserver === 'function'
        ? new MutationObserver(muts => {
            if (muts.some(m => [...m.addedNodes].some(n => n && n.nodeType === 1))) changed = true;
          })
        : null;
      if (obs) obs.observe(zone, { childList: true, subtree: true });
      const makeDt = () => {
        const dt = new DataTransfer();
        files.forEach(f => dt.items.add(f));
        return dt;
      };
      const ways = [
        ['paste', () => {
          if (typeof composer.focus === 'function') composer.focus();
          composer.dispatchEvent(new ClipboardEvent('paste', { clipboardData: makeDt(), bubbles: true, cancelable: true }));
        }],
        ['drop', () => {
          const dt = makeDt();
          for (const type of ['dragenter', 'dragover', 'drop']) {
            zone.dispatchEvent(new DragEvent(type, { dataTransfer: dt, bubbles: true, cancelable: true }));
          }
        }],
        ['file-input', () => {
          const allFi = [...root.querySelectorAll('input[type="file"]')];
          const fi = allFi.find(i => !i.accept || i.accept === '*' || i.accept.includes('*/*'))
            || allFi.find(i => !i.accept || /image|video|audio|pdf|text|\*/.test(i.accept))
            || allFi[0];
          if (!fi) return;
          fi.files = makeDt().files;
          fi.dispatchEvent(new Event('change', { bubbles: true }));
        }],
      ];
      try {
        for (const [via, run] of ways) {
          changed = false;
          try { run(); } catch { continue; }
          const deadline = Date.now() + 3600;
          while (Date.now() < deadline && !changed) {
            await bgSleep(75);
          }
          if (changed) {
            // Wait for upload preview/spinner to settle before submitting (Angular + React/Base UI)
            const settleEnd = Date.now() + 18000;
            while (Date.now() < settleEnd) {
              const spinner = zone.querySelector && zone.querySelector(
                'mat-progress-spinner, mat-progress-bar, [role="progressbar"], [aria-busy="true"], [class*="spinner" i], [class*="uploading" i]'
              );
              const attUploading = typeof this.inspectComposerAttachment === 'function' &&
                Boolean((this.inspectComposerAttachment(root) || {}).source === 'upload_progress');
              const sendStillDisabled = typeof this.getComposerSendState === 'function' &&
                this.getComposerSendState(root) === 'disabled';
              if ((!spinner || !isVisible(spinner)) && !attUploading && !sendStillDisabled) break;
              await bgSleep(180);
            }
            await bgSleep(250);
            return { attached: files.length, via };
          }
        }
        return { attached: 0, via: '', error: 'Gemini composer did not accept synthetic file attachment.' };
      } finally {
        if (obs) obs.disconnect();
      }
    },
    async submitPrompt(doc, text, opts) {
      const root = doc || document;
      const allowNonEmpty = Boolean(opts && opts.allowNonEmpty);
      const allowStaleOnly = Boolean(opts && opts.allowStaleOnly);
      const lastSubmittedPrompt = String((opts && opts.lastSubmittedPrompt) || '');
      const extraStaleList = Array.isArray(opts && opts.autoInjectedPrompts) ? opts.autoInjectedPrompts : [];
      const allowAttachments = Boolean(opts && opts.allowAttachments);
      if (this.isGenerating(root)) return { ok: false, reason: 'Model is currently generating' };
      const composer = this.findComposer(root);
      if (!composer) return { ok: false, reason: 'Chat composer not found' };
      const hasAttachNow = typeof this.hasComposerAttachment === 'function' && this.hasComposerAttachment(root);
      if (!allowAttachments && hasAttachNow) {
        return { ok: false, hasUserAttachment: true, reason: 'User attachment present in composer' };
      }
      const existing = getEditableText(composer);
      if (existing && (!allowNonEmpty || (allowStaleOnly && !isStaleAutoContinueText(existing, text, lastSubmittedPrompt, extraStaleList)))) {
        // Never overwrite or hijack text already staged in the composer by the user.
        return { ok: false, hasUserDraft: true, reason: allowStaleOnly ? 'User draft present in composer' : 'Composer not empty' };
      }
      const initialUserCount = typeof this.findUserTurns === 'function' ? this.findUserTurns(root).length : 0;
      const initialModelCount = typeof this.findModelTurns === 'function' ? this.findModelTurns(root).length : 0;
      const existingMatchesTarget = Boolean(existing && normalizeForCompare(existing) === normalizeForCompare(text));
      let textConfirmedInComposer = existingMatchesTarget;
      const didSubmitTakeEffect = () => {
        if (this.isGenerating(root)) return true;
        if (textConfirmedInComposer && !getEditableText(composer)) return true;
        if (typeof this.findUserTurns === 'function' && this.findUserTurns(root).length > initialUserCount) return true;
        if (typeof this.findModelTurns === 'function' && this.findModelTurns(root).length > initialModelCount) return true;
        if (hasAttachNow && typeof this.hasComposerAttachment === 'function' && !this.hasComposerAttachment(root)) return true;
        return false;
      };
      const isReactLexicalComposer = Boolean(
        (composer.isContentEditable || (composer.getAttribute && composer.getAttribute('contenteditable') === 'true')) &&
        (
          (composer.hasAttribute && composer.hasAttribute('data-lexical-editor')) ||
          (
            !(composer.classList && composer.classList.contains('ql-editor')) &&
            !(composer.closest && composer.closest('rich-textarea'))
          )
        )
      );
      let cdpInsertAttempted = false;
      // The userscript also exposes __reboundCdpSend, but only to reach the server: it refuses keyboard orders.
      const hasCdpInput = typeof window !== 'undefined' && typeof window.__reboundCdpSend === 'function' && !window.__reboundUserscriptMode;
      const cdpInsertFresh = async () => {
        if (cdpInsertAttempted || !hasCdpInput) return;
        cdpInsertAttempted = true;
        try {
          if (typeof composer.focus === 'function') composer.focus();
          if (typeof document !== 'undefined' && document.activeElement !== composer && typeof composer.getBoundingClientRect === 'function') {
            const r = composer.getBoundingClientRect();
            if (r && r.width > 4 && r.height > 4) {
              await window.__reboundCdpSend({
                type: 'CDP_CLICK_POINT',
                x: r.left + Math.min(24, r.width / 2),
                y: r.top + Math.min(14, r.height / 2),
                showCursor: false,
              }).catch(() => {});
              await bgSleep(25);
            }
          }
          const selectAllInComposer = () => {
            const sel = typeof window.getSelection === 'function' ? window.getSelection() : null;
            if (sel && typeof document.createRange === 'function') {
              const range = document.createRange();
              range.selectNodeContents(composer);
              sel.removeAllRanges();
              sel.addRange(range);
            }
          };
          // Clear composer ONLY via editor-native deletion (trusted CDP Ctrl+A + Backspace).
          // NEVER call composer.replaceChildren() or execCommand('delete') before CDP_INSERT_TEXT on
          // React/Lexical editors: wiping DOM nodes behind Lexical's back leaves its internal EditorState
          // intact and causes Input.insertText to concatenate a duplicate copy right onto the first copy.
          for (let clearTry = 0; clearTry < 2 && getEditableText(composer); clearTry++) {
            if (typeof composer.focus === 'function') composer.focus();
            selectAllInComposer();
            await window.__reboundCdpSend({ type: 'CDP_PRESS_KEY', key: 'a', code: 'KeyA', ctrlKey: true }).catch(() => {});
            await window.__reboundCdpSend({ type: 'CDP_PRESS_KEY', key: 'Backspace', code: 'Backspace' }).catch(() => {});
            await bgSleep(65);
          }
          if (!isReactLexicalComposer && getEditableText(composer)) {
            try {
              if (typeof document.execCommand === 'function') {
                selectAllInComposer();
                document.execCommand('selectAll', false);
                document.execCommand('delete', false);
              }
            } catch { /* ignore */ }
            await bgSleep(35);
          }
          if (!getEditableText(composer)) {
            await window.__reboundCdpSend({ type: 'CDP_INSERT_TEXT', text });
            for (let w = 0; w < 8; w++) {
              await bgSleep(35);
              const cur = getEditableText(composer);
              if (cur) textConfirmedInComposer = true;
              if (normalizeForCompare(cur) === normalizeForCompare(text)) break;
            }
          }
        } catch {
          // ignore CDP insert error and verify final DOM value below
        }
      };
      const insertTextLexicalSafe = async () => {
        try {
          if (typeof composer.focus === 'function') composer.focus();
          const sel = typeof window.getSelection === 'function' ? window.getSelection() : null;
          if (sel && typeof document.createRange === 'function') {
            const range = document.createRange();
            range.selectNodeContents(composer);
            sel.removeAllRanges();
            sel.addRange(range);
          }
          if (getEditableText(composer)) {
            try { document.execCommand('selectAll', false); } catch { /* ignore */ }
            try { document.execCommand('delete', false); } catch { /* ignore */ }
            await bgSleep(45);
          }
          if (!getEditableText(composer) && typeof DataTransfer === 'function' && typeof ClipboardEvent === 'function') {
            const dt = new DataTransfer();
            dt.setData('text/plain', text);
            composer.dispatchEvent(new ClipboardEvent('paste', {
              clipboardData: dt,
              bubbles: true,
              cancelable: true,
            }));
            for (let w = 0; w < 6; w++) {
              await bgSleep(30);
              const cur = getEditableText(composer);
              if (cur) textConfirmedInComposer = true;
              if (normalizeForCompare(cur) === normalizeForCompare(text)) return true;
            }
          }
        } catch { /* fallback below */ }
        return normalizeForCompare(getEditableText(composer)) === normalizeForCompare(text);
      };
      // If the composer already holds the exact target prompt, reuse it without clearing/reinserting
      // (avoids Lexical state-reconciliation duplicates when retrying submission).
      if (existingMatchesTarget) {
        cdpInsertAttempted = true;
      } else if (isReactLexicalComposer && hasCdpInput) {
        // On React/Lexical composers (e.g. Google Pro AI / Base UI), prefer a single trusted CDP_INSERT_TEXT
        // directly instead of setEditableValue() (which runs execCommand + replaceChildren() and can cause
        // Lexical to double/triple the prompt when reconciling internal state with DOM mutations).
        await cdpInsertFresh();
        if (getEditableText(composer)) textConfirmedInComposer = true;
        if (!didSubmitTakeEffect() && !getEditableText(composer)) {
          if (!setEditableValue(composer, text)) {
            return { ok: false, reason: 'Failed to write prompt into composer' };
          }
          if (getEditableText(composer)) textConfirmedInComposer = true;
        }
      } else if (isReactLexicalComposer) {
        // Extension-only mode (no CDP): use Lexical-native paste event first to avoid DOM/EditorState duplication.
        const pastedOk = await insertTextLexicalSafe();
        if (!pastedOk && !didSubmitTakeEffect() && !getEditableText(composer)) {
          if (!setEditableValue(composer, text)) {
            return { ok: false, reason: 'Failed to write prompt into composer' };
          }
          if (getEditableText(composer)) textConfirmedInComposer = true;
        }
      } else {
        if (!setEditableValue(composer, text)) {
          return { ok: false, reason: 'Failed to write prompt into composer' };
        }
        if (getEditableText(composer)) textConfirmedInComposer = true;
        if (normalizeForCompare(getEditableText(composer)) !== normalizeForCompare(text)) {
          await cdpInsertFresh();
          if (getEditableText(composer)) textConfirmedInComposer = true;
        }
      }
      const actualBeforeWait = getEditableText(composer);
      if (actualBeforeWait) textConfirmedInComposer = true;
      if (!didSubmitTakeEffect() && !actualBeforeWait) {
        return { ok: false, reason: 'Composer remained empty after prompt insert' };
      }
      if (!didSubmitTakeEffect() && actualBeforeWait && normalizeForCompare(actualBeforeWait) !== normalizeForCompare(text)) {
        return { ok: false, reason: 'Composer text mismatch before send (aborted to prevent duplicate)' };
      }
      let sendBtn = null;
      const deadline = Date.now() + (hasAttachNow ? 4500 : 1200);
      while (Date.now() < deadline) {
        await bgSleep(35);
        if (didSubmitTakeEffect()) return { ok: true };
        const attNow = hasAttachNow && typeof this.inspectComposerAttachment === 'function'
          ? this.inspectComposerAttachment(root)
          : null;
        if (attNow && attNow.source === 'upload_progress') {
          continue;
        }
        sendBtn = this.findSendButton(root);
        if (sendBtn) break;
        // On non-CDP-first editors, retry ONCE via trusted CDP_INSERT_TEXT ONLY if not yet attempted
        // and text mismatched or the app explicitly says Send is disabled/mic-only.
        if (
          !cdpInsertAttempted &&
          deadline - Date.now() < 850 &&
          typeof window !== 'undefined' &&
          typeof window.__reboundCdpSend === 'function'
        ) {
          const curTxt = getEditableText(composer);
          const curSendState = typeof this.getComposerSendState === 'function' ? this.getComposerSendState(root) : 'unknown';
          if (
            normalizeForCompare(curTxt) !== normalizeForCompare(text) ||
            curSendState === 'disabled' ||
            curSendState === 'mic_only'
          ) {
            await cdpInsertFresh();
          } else {
            cdpInsertAttempted = true;
          }
        }
      }
      if (didSubmitTakeEffect()) return { ok: true };
      const actualBeforeClick = getEditableText(composer);
      if (actualBeforeClick && normalizeForCompare(actualBeforeClick) !== normalizeForCompare(text)) {
        return { ok: false, reason: 'Composer text mismatch before send (aborted to prevent duplicate)' };
      }
      if (!allowAttachments && typeof this.hasComposerAttachment === 'function' && this.hasComposerAttachment(root)) {
        return { ok: false, hasUserAttachment: true, reason: 'User attachment present in composer' };
      }
      const isSendExplicitlyDisabled = btn => Boolean(
        btn && btn.isConnected && (btn.disabled || btn.getAttribute('aria-disabled') === 'true')
      );
      if (sendBtn) {
        if (typeof sendBtn.scrollIntoView === 'function') {
          try { sendBtn.scrollIntoView({ block: 'nearest', inline: 'nearest' }); } catch { /* ignore */ }
        }
        sendBtn.click();
        const confirmEnd = Date.now() + (hasAttachNow ? 2600 : 1200);
        while (Date.now() < confirmEnd) {
          await bgSleep(45);
          if (didSubmitTakeEffect()) {
            return { ok: true };
          }
        }
        // If Gemini explicitly disabled the Send button after click (request in flight), wait a grace window
        // and NEVER fire duplicate clicks/Enter while it stays disabled.
        if (isSendExplicitlyDisabled(sendBtn)) {
          const graceEnd = Date.now() + 1800;
          while (Date.now() < graceEnd) {
            await bgSleep(60);
            if (didSubmitTakeEffect()) {
              return { ok: true };
            }
          }
          if (isSendExplicitlyDisabled(sendBtn)) {
            return { ok: true, pending: true };
          }
        }
        // Fallback 0a: native form.requestSubmit() for React/Base UI forms with an onSubmit handler.
        const ownerForm = sendBtn.closest ? sendBtn.closest('form') : null;
        if (
          !didSubmitTakeEffect() &&
          !this.isGenerating(root) &&
          ownerForm &&
          typeof ownerForm.requestSubmit === 'function'
        ) {
          try {
            const freshForForm = this.findSendButton(root);
            const isSubmitControl = Boolean(
              freshForForm &&
              ownerForm.contains(freshForForm) &&
              String((freshForForm.getAttribute && freshForForm.getAttribute('type')) || freshForForm.type || '').toLowerCase() === 'submit'
            );
            ownerForm.requestSubmit(isSubmitControl ? freshForForm : undefined);
          } catch { /* ignore */ }
          const formEnd = Date.now() + 900;
          while (Date.now() < formEnd) {
            await bgSleep(45);
            if (didSubmitTakeEffect()) {
              return { ok: true };
            }
          }
        }
        // Fallback 0b: trusted CDP pointer click on the Send button (handles React/Base UI handlers ignoring synthetic .click()).
        if (!didSubmitTakeEffect() && !this.isGenerating(root) && typeof window !== 'undefined' && typeof window.__reboundCdpSend === 'function') {
          const freshSendBtn = this.findSendButton(root);
          const r = freshSendBtn && typeof freshSendBtn.getBoundingClientRect === 'function' ? freshSendBtn.getBoundingClientRect() : null;
          if (r && r.width > 4 && r.height > 4) {
            await window.__reboundCdpSend({
              type: 'CDP_CLICK_POINT',
              x: r.left + r.width / 2,
              y: r.top + r.height / 2,
              showCursor: false,
            }).catch(() => {});
            const cdpClickEnd = Date.now() + (hasAttachNow ? 2000 : 1200);
            while (Date.now() < cdpClickEnd) {
              await bgSleep(45);
              if (didSubmitTakeEffect()) {
                return { ok: true };
              }
            }
            if (isSendExplicitlyDisabled(freshSendBtn)) {
              return { ok: true, pending: true };
            }
          }
        }
      }
      // Fallback 1: focus composer (placing caret at end for Lexical) and dispatch synthetic Enter key sequence.
      const focusComposerEnd = () => {
        if (typeof composer.focus === 'function') composer.focus();
        try {
          const sel = typeof window !== 'undefined' && typeof window.getSelection === 'function' ? window.getSelection() : null;
          if (sel && typeof document !== 'undefined' && typeof document.createRange === 'function') {
            const range = document.createRange();
            range.selectNodeContents(composer);
            range.collapse(false);
            sel.removeAllRanges();
            sel.addRange(range);
          }
        } catch { /* ignore */ }
      };
      focusComposerEnd();
      for (const type of ['keydown', 'keypress', 'keyup']) {
        composer.dispatchEvent(new KeyboardEvent(type, {
          key: 'Enter',
          code: 'Enter',
          keyCode: 13,
          which: 13,
          bubbles: true,
          cancelable: true,
        }));
      }
      const enterEnd = Date.now() + 900;
      while (Date.now() < enterEnd) {
        await bgSleep(45);
        if (didSubmitTakeEffect()) {
          return { ok: true };
        }
      }
      if (sendBtn && isSendExplicitlyDisabled(sendBtn)) {
        return { ok: true, pending: true };
      }
      // Fallback 2: trusted CDP Input.dispatchKeyEvent(Enter) — works even in background tabs without stealing focus.
      if (typeof window !== 'undefined' && typeof window.__reboundCdpSend === 'function') {
        focusComposerEnd();
        await bgSleep(25);
        await window.__reboundCdpSend({ type: 'CDP_DISPATCH_ENTER', ctrlKey: false }).catch(() => {});
        const cdpEnd = Date.now() + 1200;
        while (Date.now() < cdpEnd) {
          await bgSleep(45);
          if (didSubmitTakeEffect()) {
            return { ok: true };
          }
        }
      }
      return {
        ok: false,
        reason: sendBtn
          ? 'Send click and Enter did not submit prompt'
          : 'Send button not found and Enter did not submit prompt',
      };
    },
  });

  registerAdapter('claude', {
    label: 'Claude.ai',
    supportsProjectSelector: false,
    supportsQuotaMonitor: true,
    quotaSupportLabel: 'Claude.ai (90% warning banner EN/FR + limit banner)',
    matchesHost(host) {
      return host === 'claude.ai' || host.endsWith('.claude.ai');
    },
    findStopButton(doc) {
      const root = doc || document;
      const selectors = [
        'button[aria-label*="Stop Response" i]',
        'button[aria-label*="Stop generating" i]',
        'button[aria-label*="Stop" i]',
        'button[aria-label*="Arr\u00eater" i]',
        'button[data-testid="stop-button"]',
      ];
      for (const sel of selectors) {
        for (const btn of root.querySelectorAll(sel)) {
          if (btn.closest('#rebound-autocontinue-host') || btn.closest('[data-testid="assistant-message"]')) continue;
          if (btn.disabled || btn.getAttribute('aria-disabled') === 'true' || !isVisible(btn)) continue;
          const lbl = `${(btn.getAttribute && btn.getAttribute('aria-label')) || ''} ${(btn.getAttribute && btn.getAttribute('title')) || ''} ${cleanButtonLabel(btn)}`;
          if (isNonGenerationStopLabel(lbl)) continue;
          return btn;
        }
      }
      return null;
    },
    isGenerating(doc) {
      const root = doc || document;
      if (this.findStopButton(root)) return true;
      const streaming = root.querySelector('[data-is-streaming="true"]');
      if (streaming && !streaming.closest('#rebound-autocontinue-host') && isVisible(streaming)) return true;
      return false;
    },
    findModelTurns(doc) {
      const root = doc || document;
      const raw = [...root.querySelectorAll(
        '[data-testid="assistant-message"], .font-claude-message, .font-claude-response, [data-is-streaming]'
      )].filter(el => !el.closest('#rebound-autocontinue-host'));
      return raw.filter(el => !raw.some(other => other !== el && other.contains(el)));
    },
    findUserTurns(doc) {
      const root = doc || document;
      const raw = [...root.querySelectorAll(
        '[data-testid="user-message"], .font-user-message'
      )].filter(el => !el.closest('#rebound-autocontinue-host'));
      return raw.filter(el => !raw.some(other => other !== el && other.contains(el)));
    },
    hasPendingUnansweredUserTurn(doc) {
      const root = doc || document;
      if (this.detectRateLimit(root) || this.detectErrorText(root) || this.findRetryButton(root)) return false;
      const users = this.findUserTurns(root);
      if (!users.length) return false;
      const lastUser = users[users.length - 1];
      const models = this.findModelTurns(root);
      if (!models.length) return true;
      const lastModel = models[models.length - 1];
      if (typeof lastUser.compareDocumentPosition === 'function') {
        const pos = lastUser.compareDocumentPosition(lastModel);
        if (pos & 2) return true; // lastModel precedes lastUser
      }
      return false;
    },
    extractTurnText(turnEl) {
      if (!turnEl) return '';
      try {
        const clone = turnEl.cloneNode(true);
        clone.querySelectorAll('button, [role="toolbar"], [data-testid="action-bar"]').forEach(n => n.remove());
        restoreDomReboundCallTags(clone);
        wrapDomCodeProtocolTags(clone);
        return String(clone.textContent || '').replace(/\s+\n/g, '\n').trim();
      } catch {
        return String(turnEl.textContent || '').trim();
      }
    },
    findAllowButton(doc, opts) {
      const root = doc || document;
      const btns = [...root.querySelectorAll('button, [role="button"]')].filter(
        b => !b.closest('#rebound-autocontinue-host') && isVisible(b) && !b.disabled && b.getAttribute('aria-disabled') !== 'true'
      );
      let bestBtn = null;
      let bestScore = 0;
      for (const b of btns) {
        const container = b.closest('[role="dialog"], [role="alertdialog"], form, section, [class*="permission" i], [class*="tool" i]') || b.parentElement;
        const ctxText = container ? String(container.textContent || '') : '';
        if (isNonToolPermissionContext(ctxText)) continue;
        const score = scoreAllowButton(b, ctxText, opts);
        if (score > bestScore) {
          bestScore = score;
          bestBtn = b;
        }
      }
      return bestBtn;
    },
    findContinueButton(doc) {
      const root = doc || document;
      return findAnswerContinueButton(root, this, 'button', b => /^(continue|continuer|continue generating|continuer la g\u00e9n\u00e9ration)$/i.test(cleanButtonLabel(b)));
    },
    findConfirmButton() {
      return null;
    },
    findRetryButton(doc) {
      return findErrorScopedRetryButton(doc || document, this, {
        excludedTurnSelector: '[data-testid="assistant-message"], .font-claude-message, .font-claude-response, [data-testid="user-message"], .font-user-message',
      });
    },
    detectErrorText(doc) {
      const root = doc || document;
      const els = root.querySelectorAll('[role="alert"], [data-testid*="error" i], [class*="error" i]');
      for (const el of els) {
        if (el.closest && el.closest('#rebound-autocontinue-host, [data-testid="assistant-message"], .font-claude-message, .font-claude-response, [data-testid="user-message"], .font-user-message')) continue;
        if (!isVisible(el)) continue;
        const txt = String(el.textContent || '').replace(/\s+/g, ' ').trim();
        if (txt && txt.length <= 260 && isRetryableErrorText(txt)) return txt;
      }
      return '';
    },
    detectAccountRisk(doc, nowMs) {
      return detectAccountRiskInDoc(doc || document, '[data-testid="assistant-message"], .font-claude-message, .font-claude-response, [data-testid="user-message"], .font-user-message', nowMs, this);
    },
    detectRateLimit(doc, nowMs) {
      const root = doc || document;
      const isInsideTurn = el => Boolean(
        el && el.closest && el.closest('[data-testid="assistant-message"], .font-claude-message, .font-claude-response, [data-testid="user-message"], .font-user-message')
      );
      const tryEl = el => {
        if (!el || el.closest('#rebound-autocontinue-host') || isInsideTurn(el) || holdsDraft(el) || !isVisible(el)) return null;
        const raw = (typeof el.innerText === 'string' && el.innerText.trim()) ? el.innerText : el.textContent;
        const txt = String(raw || '').replace(/\s+/g, ' ').trim();
        if (!txt || txt.length > 320) return null;
        return parseRateLimitBanner(txt, nowMs) || parseFrequencyThrottle(txt, { nowMs });
      };
      let fallbackHit = null;
      const considerEl = el => {
        const hit = tryEl(el);
        if (!hit) return null;
        if (hit.waitSeconds > 0 || hit.isFrequencyThrottle) return hit;
        let p = el && el.parentElement;
        for (let depth = 0; depth < 2 && p; depth += 1, p = p.parentElement) {
          const parentHit = tryEl(p);
          if (parentHit && (parentHit.waitSeconds > 0 || parentHit.isFrequencyThrottle)) {
            return parentHit;
          }
        }
        if (!fallbackHit) fallbackHit = hit;
        return null;
      };
      const selectors = [
        '[role="alert"]',
        '[role="status"]',
        '[data-testid*="limit" i]',
        '[data-testid*="usage" i]',
        '[data-testid*="banner" i]',
        '[class*="toast" i]',
        '[class*="limit" i]',
        '[class*="quota" i]',
        '[class*="banner" i]',
        '[class*="warning" i]',
        '[class*="error" i]',
        'form div, form p, form span',
        'fieldset div, fieldset p, fieldset span',
      ];
      for (const sel of selectors) {
        for (const el of root.querySelectorAll(sel)) {
          const hit = considerEl(el);
          if (hit) return hit;
        }
      }
      if (fallbackHit) return fallbackHit;
      const models = this.findModelTurns(root);
      const lastM = models.length ? models[models.length - 1] : null;
      if (lastM) {
        const lt = this.extractTurnText(lastM);
        if (lt && lt.length <= 260) {
          const hit = parseTurnFrequencyThrottle(lt, { nowMs });
          if (hit) return hit;
        }
      }
      return null;
    },
    detectUsageWarning(doc) {
      const root = doc || document;
      const isInsideTurn = el => Boolean(
        el && el.closest && el.closest('[data-testid="assistant-message"], .font-claude-message, .font-claude-response, [data-testid="user-message"], .font-user-message')
      );
      const tryEl = el => {
        if (!el || el.closest('#rebound-autocontinue-host') || isInsideTurn(el) || !isVisible(el)) return null;
        const txt = String(el.textContent || '').replace(/\s+/g, ' ').trim();
        if (!txt || txt.length > 320) return null;
        return parseClaudeUsageWarningBanner(txt);
      };
      const selectors = [
        '[role="alert"]',
        '[role="status"]',
        '[data-testid*="usage" i]',
        '[data-testid*="limit" i]',
        '[data-testid*="warning" i]',
        '[data-testid*="banner" i]',
        '[class*="usage" i]',
        '[class*="limit" i]',
        '[class*="warning" i]',
        '[class*="banner" i]',
        'form div, form p, form span',
        'fieldset div, fieldset p, fieldset span',
      ];
      for (const sel of selectors) {
        for (const el of root.querySelectorAll(sel)) {
          const hit = tryEl(el);
          if (hit) return hit;
        }
      }
      return null;
    },
    detectConversationTitle(doc) {
      const root = doc || document;
      return String((root && root.title) || '').replace(/\s*[-|·]\s*Claude\s*$/i, '').trim();
    },
    detectConnectorHints() {
      return '';
    },
    findComposer(doc) {
      const root = doc || document;
      const excluded = '#rebound-autocontinue-host, [data-testid="assistant-message"], [data-testid="user-message"], [role="dialog"], [role="alertdialog"], nav, aside, header';
      const selectors = [
        'div.ProseMirror[contenteditable="true"]',
        '[data-testid="chat-input"][contenteditable="true"]',
        'div[contenteditable="true"][role="textbox"]',
        'textarea[placeholder*="Claude" i]',
        'textarea',
      ];
      for (const sel of selectors) {
        const matches = [...root.querySelectorAll(sel)].filter(e => !(e.closest && e.closest(excluded)) && isVisible(e));
        if (matches.length === 1) return matches[0];
        if (matches.length > 1) {
          matches.sort((a, b) => {
            const ba = typeof a.getBoundingClientRect === 'function' ? Number((a.getBoundingClientRect() || {}).bottom || 0) : 0;
            const bb = typeof b.getBoundingClientRect === 'function' ? Number((b.getBoundingClientRect() || {}).bottom || 0) : 0;
            return bb - ba;
          });
          return matches[0];
        }
      }
      return null;
    },
    getComposerSendState(doc) {
      const root = doc || document;
      if (this.isGenerating(root)) return 'unknown';
      if (this.findSendButton(root)) return 'enabled';
      const disabledSelectors = [
        'button[aria-label*="Send Message" i][disabled]',
        'button[aria-label*="Send Message" i][aria-disabled="true"]',
        'button[aria-label*="Send" i][disabled]',
        'button[aria-label*="Send" i][aria-disabled="true"]',
        'button[aria-label*="Envoyer" i][disabled]',
        'button[aria-label*="Envoyer" i][aria-disabled="true"]',
        'button[data-testid="send-button"][disabled]',
        'button[data-testid="send-button"][aria-disabled="true"]',
      ];
      for (const sel of disabledSelectors) {
        const btn = [...root.querySelectorAll(sel)].find(b => !(b.closest && b.closest('#rebound-autocontinue-host')) && isVisible(b));
        if (btn) return 'disabled';
      }
      return 'unknown';
    },
    findComposerZone(doc) {
      const root = doc || document;
      const comp = this.findComposer(root);
      if (!comp) return null;
      const zone = comp.closest && comp.closest('fieldset, form, [data-testid="chat-input-ssr"], [class*="composer" i]');
      if (zone && !zone.querySelector('[data-testid="assistant-message"], [data-testid="user-message"]')) return zone;
      return (comp.parentElement && comp.parentElement.parentElement) || comp.parentElement || comp;
    },
    inspectComposerAttachment(doc) {
      const root = doc || document;
      const none = { attached: false, source: 'none', detail: '' };
      const zone = this.findComposerZone(root);
      if (!zone || typeof zone.querySelectorAll !== 'function') return none;
      const ignore = el => !el || !isVisible(el) || Boolean(
        el.closest && el.closest('#rebound-autocontinue-host, [data-testid="assistant-message"], [data-testid="user-message"], nav, header, aside')
      );
      const removeSelectors = [
        'button[aria-label*="Remove" i]',
        'button[aria-label*="Delete" i]',
        'button[aria-label*="Supprimer" i]',
        'button[aria-label*="Retirer" i]',
        '[data-testid*="file-thumbnail" i] button',
        '[data-testid*="attachment" i] button',
      ];
      for (const sel of removeSelectors) {
        for (const n of [...zone.querySelectorAll(sel)]) {
          if (ignore(n)) continue;
          const lbl = String((n.getAttribute && n.getAttribute('aria-label')) || cleanButtonLabel(n) || 'Remove attachment').trim();
          if (/\b(?:send|envoyer|attach|upload|add|ajouter|joindre|model|style|tools|search)\b/i.test(lbl)) continue;
          return { attached: true, source: 'remove_button', detail: lbl.slice(0, 64) };
        }
      }
      for (const sel of ['img[src^="blob:"]', 'img[src^="data:image/"]', '[data-testid*="file-thumbnail" i]', '[data-testid*="attachment-preview" i]']) {
        for (const n of [...zone.querySelectorAll(sel)]) {
          if (ignore(n)) continue;
          if (n.tagName === 'IMG' && /^data:image\/svg\+xml/i.test(String(n.getAttribute('src') || ''))) continue;
          return { attached: true, source: 'preview_media', detail: 'staged attachment' };
        }
      }
      return none;
    },
    hasComposerAttachment(doc) {
      return Boolean(this.inspectComposerAttachment(doc).attached);
    },
    findSendButton(doc) {
      const root = doc || document;
      const selectors = [
        'button[aria-label*="Send Message" i]',
        'button[aria-label*="Send" i]',
        'button[aria-label*="Envoyer" i]',
        'button[data-testid="send-button"]',
      ];
      for (const sel of selectors) {
        const btn = [...root.querySelectorAll(sel)].find(
          b => !b.closest('#rebound-autocontinue-host') && isVisible(b) && !b.disabled && b.getAttribute('aria-disabled') !== 'true'
        );
        if (btn) return btn;
      }
      return null;
    },
    async submitPrompt(doc, text, opts) {
      const root = doc || document;
      if (this.isGenerating(root)) return { ok: false, reason: 'Model is currently generating' };
      const composer = this.findComposer(root);
      if (!composer) return { ok: false, reason: 'Claude composer not found' };
      const allowNonEmpty = Boolean(opts && opts.allowNonEmpty);
      const allowStaleOnly = Boolean(opts && opts.allowStaleOnly);
      const allowAttachments = Boolean(opts && opts.allowAttachments);
      const lastSubmittedPrompt = String((opts && opts.lastSubmittedPrompt) || '');
      const extraStaleList = Array.isArray(opts && opts.autoInjectedPrompts) ? opts.autoInjectedPrompts : [];
      if (!allowAttachments && typeof this.hasComposerAttachment === 'function' && this.hasComposerAttachment(root)) {
        return { ok: false, hasUserAttachment: true, reason: 'User attachment present in composer' };
      }
      const existing = getEditableText(composer);
      if (existing && (!allowNonEmpty || (allowStaleOnly && !isStaleAutoContinueText(existing, text, lastSubmittedPrompt, extraStaleList)))) {
        return { ok: false, hasUserDraft: true, reason: allowStaleOnly ? 'User draft present in composer' : 'Composer already has unsent text' };
      }
      const initialUserCount = typeof this.findUserTurns === 'function' ? this.findUserTurns(root).length : 0;
      const initialModelCount = typeof this.findModelTurns === 'function' ? this.findModelTurns(root).length : 0;
      const didSubmitTakeEffect = () => {
        if (this.isGenerating(root)) return true;
        if (!getEditableText(composer)) return true;
        if (typeof this.findUserTurns === 'function' && this.findUserTurns(root).length > initialUserCount) return true;
        if (typeof this.findModelTurns === 'function' && this.findModelTurns(root).length > initialModelCount) return true;
        return false;
      };
      if (typeof composer.focus === 'function') composer.focus();
      if (composer.tagName === 'TEXTAREA' || composer.tagName === 'INPUT') {
        composer.value = text;
        composer.dispatchEvent(new Event('input', { bubbles: true }));
      } else {
        composer.textContent = text;
        composer.dispatchEvent(new Event('input', { bubbles: true }));
      }
      await bgSleep(120);
      const actualNow = getEditableText(composer);
      if (actualNow && normalizeForCompare(actualNow) !== normalizeForCompare(text)) {
        return { ok: false, reason: 'Composer text mismatch before send (aborted to prevent duplicate)' };
      }
      const sendBtn = this.findSendButton(root);
      if (sendBtn) {
        sendBtn.click();
        const clickEnd = Date.now() + 450;
        while (Date.now() < clickEnd) {
          await bgSleep(45);
          if (didSubmitTakeEffect()) return { ok: true };
        }
      }
      if (typeof KeyboardEvent === 'function') {
        if (typeof composer.focus === 'function') composer.focus();
        composer.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', code: 'Enter', keyCode: 13, which: 13, bubbles: true, cancelable: true }));
        const enterEnd = Date.now() + 350;
        while (Date.now() < enterEnd) {
          await bgSleep(45);
          if (didSubmitTakeEffect()) return { ok: true };
        }
      }
      if (typeof window !== 'undefined' && typeof window.__reboundCdpSend === 'function') {
        if (typeof composer.focus === 'function') composer.focus();
        await window.__reboundCdpSend({ type: 'CDP_DISPATCH_ENTER', ctrlKey: false }).catch(() => {});
        const cdpEnd = Date.now() + 500;
        while (Date.now() < cdpEnd) {
          await bgSleep(45);
          if (didSubmitTakeEffect()) return { ok: true };
        }
      }
      return sendBtn
        ? { ok: false, reason: 'Send click and Enter did not submit prompt' }
        : { ok: false, reason: 'Send button not found' };
    },
  });

  function detectDeepSeekWebSearchActive(doc) {
    const root = doc || (typeof document !== 'undefined' ? document : null);
    if (!root || typeof root.querySelectorAll !== 'function') return false;
    const btns = [...root.querySelectorAll('button, [role="button"], [aria-pressed]')];
    for (const b of btns) {
      if (!b || (b.closest && b.closest('#rebound-autocontinue-host, .ds-markdown, [data-message-author-role="assistant"], [data-message-author-role="user"], .ds-assistant-message, .ds-user-message'))) continue;
      if (!isVisible(b)) continue;
      const lbl = `${cleanButtonLabel(b)} ${(b.getAttribute && b.getAttribute('aria-label')) || ''} ${(b.getAttribute && b.getAttribute('title')) || ''}`.replace(/\s+/g, ' ').trim();
      if (!/\b(?:search|web\s*search|recherche|rechercher)\b|\u8054\u7f51\u641c\u7d22/i.test(lbl)) continue;
      const pressed = String((b.getAttribute && b.getAttribute('aria-pressed')) || '').toLowerCase();
      const dataState = String((b.getAttribute && b.getAttribute('data-state')) || '').toLowerCase();
      const ariaChecked = String((b.getAttribute && b.getAttribute('aria-checked')) || '').toLowerCase();
      if (pressed === 'true' || ariaChecked === 'true' || dataState === 'on' || dataState === 'checked' || dataState === 'active') {
        return true;
      }
      const cls = String(b.className || '');
      if (/\b(?:selected|active|checked|is-active|ds-toggle-button--selected)\b/i.test(cls)) {
        return true;
      }
    }
    return false;
  }

  function isDeepSeekControlExcluded(el) {
    const lbl = `${cleanButtonLabel(el)} ${(el.getAttribute && el.getAttribute('aria-label')) || ''} ${(el.getAttribute && el.getAttribute('title')) || ''}`.replace(/\s+/g, ' ').trim();
    if (/(?:deepthink|r1|raisonnement|\bsearch\b|web\s*search|recherch|attach|upload|joindre|dictat|micro|voice|speech|voix|stop|arr\u00eater|retry|r\u00e9essayer|\u6df1\u5ea6\u601d\u8003|\u8054\u7f51\u641c\u7d22|\u505c\u6b62)/i.test(lbl)) {
      return true;
    }
    if (el.getAttribute && el.getAttribute('aria-pressed') !== null) return true;
    return false;
  }

  registerAdapter('deepseek', {
    label: 'DeepSeek',
    supportsProjectSelector: true,
    supportsToolBridge: true,
    supportsAllowPrompts: false,
    supportsQuotaMonitor: false,
    defaultResultBudgetChars: 28000,
    contextWindowTokens: 128000,
    newChatUrl: 'https://chat.deepseek.com/',
    matchesHost(host) {
      return host === 'chat.deepseek.com' || host.endsWith('.chat.deepseek.com');
    },
    isLoginPage() {
      const p = typeof location !== 'undefined' ? String(location.pathname || '').toLowerCase() : '';
      return /\/(?:sign_in|login|register|forgot_password)\b/.test(p);
    },
    detectWebToolsActive(doc) {
      return detectDeepSeekWebSearchActive(doc);
    },
    findStopButton(doc) {
      const root = doc || document;
      const selectors = [
        'button[aria-label*="Stop" i]',
        'button[aria-label*="Arr\u00eater" i]',
        '[role="button"][aria-label*="Stop" i]',
        '[role="button"][aria-label*="Arr\u00eater" i]',
        'button[data-testid*="stop" i]',
        '[role="button"][data-testid*="stop" i]',
      ];
      for (const sel of selectors) {
        for (const btn of root.querySelectorAll(sel)) {
          if (btn.closest && btn.closest('#rebound-autocontinue-host, .ds-markdown, [data-message-author-role="assistant"], [data-message-author-role="user"]')) continue;
          if (btn.disabled || (btn.getAttribute && btn.getAttribute('aria-disabled') === 'true') || !isVisible(btn)) continue;
          const lbl = `${cleanButtonLabel(btn)} ${(btn.getAttribute && btn.getAttribute('aria-label')) || ''}`.toLowerCase();
          if (isNonGenerationStopLabel(lbl)) continue;
          return btn;
        }
      }
      for (const btn of root.querySelectorAll('button, [role="button"]')) {
        if (btn.closest && btn.closest('#rebound-autocontinue-host, .ds-markdown, [data-message-author-role="assistant"], [data-message-author-role="user"]')) continue;
        if (btn.disabled || (btn.getAttribute && btn.getAttribute('aria-disabled') === 'true') || !isVisible(btn)) continue;
        const lbl = cleanButtonLabel(btn);
        if (/^(?:stop|stop generating|arr\u00eater|arr\u00eater la g\u00e9n\u00e9ration|\u505c\u6b62|\u505c\u6b62\u751f\u6210)$/i.test(lbl)) {
          return btn;
        }
      }
      // DeepSeek icon-only Stop square inside composer zone (visible while DeepThink / streaming is active).
      const zone = typeof this.findComposerZone === 'function' ? this.findComposerZone(root) : null;
      if (zone && typeof zone.querySelectorAll === 'function') {
        for (const btn of zone.querySelectorAll('button, [role="button"]')) {
          if (!btn || (btn.closest && btn.closest('#rebound-autocontinue-host, .ds-markdown, [data-message-author-role="assistant"], [data-message-author-role="user"]'))) continue;
          if (btn.disabled || (btn.getAttribute && btn.getAttribute('aria-disabled') === 'true') || !isVisible(btn)) continue;
          if (btn.getAttribute && btn.getAttribute('aria-pressed') !== null) continue;
          const lbl = `${cleanButtonLabel(btn)} ${(btn.getAttribute && btn.getAttribute('aria-label')) || ''} ${(btn.getAttribute && btn.getAttribute('title')) || ''}`.trim();
          if (isNonGenerationStopLabel(lbl)) continue;
          if (/\b(?:send|envoyer|submit|deepthink|r1|search|recherch|attach|upload|joindre|mic|voice|voix)\b/i.test(lbl)) continue;
          const svgs = typeof btn.querySelectorAll === 'function' ? btn.querySelectorAll('svg') : [];
          for (const svg of svgs) {
            if (typeof svg.querySelector === 'function' && svg.querySelector('path, polygon')) continue;
            const rects = typeof svg.querySelectorAll === 'function'
              ? [...svg.querySelectorAll('rect')].filter(r => {
                  if (r.closest && r.closest('defs, clipPath, mask')) return false;
                  const fill = String((r.getAttribute && r.getAttribute('fill')) || '').trim().toLowerCase();
                  return fill !== 'none' && fill !== 'transparent';
                })
              : [];
            if (rects.length === 1) return btn;
          }
        }
      }
      return null;
    },
    isGenerating(doc) {
      const root = doc || document;
      if (this.findStopButton(root)) return true;
      const streamingNodes = root.querySelectorAll('[data-is-streaming="true"], .ds-loading');
      for (const streaming of streamingNodes) {
        if (streaming.closest && streaming.closest('#rebound-autocontinue-host, nav, aside, [role="navigation"], [class*="sidebar" i], [class*="history" i]')) continue;
        if (isVisible(streaming)) return true;
      }
      return false;
    },
    findModelTurns(doc) {
      const root = doc || document;
      const raw = [...root.querySelectorAll(
        '.ds-markdown, [data-message-author-role="assistant"], .ds-assistant-message'
      )].filter(el => !(el.closest && el.closest('#rebound-autocontinue-host, .ds-think-content, .ds-thinking-content, [data-testid="think-content"]')));
      return raw.filter(el => !raw.some(other => other !== el && other.contains && other.contains(el)));
    },
    findUserTurns(doc) {
      const root = doc || document;
      const direct = [...root.querySelectorAll(
        '[data-message-author-role="user"], .ds-user-message'
      )].filter(el => !(el.closest && el.closest('#rebound-autocontinue-host')));
      if (direct.length) {
        return direct.filter(el => !direct.some(other => other !== el && other.contains && other.contains(el)));
      }
      const fallback = [...root.querySelectorAll('.ds-message')].filter(el => {
        if (el.closest && el.closest('#rebound-autocontinue-host, [role="alert"], [role="status"]')) return false;
        if (el.querySelector && el.querySelector('.ds-markdown, .ds-think-content, .ds-thinking-content, [role="alert"], [role="status"]')) return false;
        return Boolean(String(el.textContent || '').trim());
      });
      return fallback.filter(el => !fallback.some(other => other !== el && other.contains && other.contains(el)));
    },
    extractThoughtText(turnEl, doc) {
      const thoughtSel = '.ds-think-content, .ds-thinking-content, [data-testid="think-content"]';
      const cleanThoughtNode = node => {
        if (!node) return '';
        try {
          const clone = typeof node.cloneNode === 'function' ? node.cloneNode(true) : null;
          if (!clone) return String(node.textContent || '').trim();
          if (typeof clone.querySelectorAll === 'function') {
            clone.querySelectorAll(
              '.md-code-block-banner, .md-code-block-banner-wrap, .md-code-block-header, ' +
              '[class*="code-block-banner"], [class*="code-block-header"], [class*="code-header"], [class*="code-toolbar"], ' +
              '.rebound-dom-ui, button, [role="toolbar"]'
            ).forEach(n => n.remove());
          }
          restoreDomReboundCallTags(clone);
          return String(clone.textContent || '').replace(/[ \t]+\n/g, '\n').trim();
        } catch {
          return String(node.textContent || '').trim();
        }
      };
      const collectFrom = container => {
        if (!container || typeof container.querySelectorAll !== 'function') return '';
        const nodes = [...container.querySelectorAll(thoughtSel)].filter(
          n => !(n.closest && n.closest('#rebound-autocontinue-host'))
        );
        if (!nodes.length) return '';
        return nodes.map(cleanThoughtNode).filter(Boolean).join('\n\n').trim();
      };
      if (turnEl) {
        const direct = collectFrom(turnEl);
        if (direct) return direct;
        const msgBox = turnEl.closest
          ? turnEl.closest('.ds-message, [data-message-author-role="assistant"], .ds-assistant-message')
          : null;
        if (msgBox) {
          const inBox = collectFrom(msgBox);
          if (inBox) return inBox;
        }
        let sib = turnEl.previousElementSibling;
        let hops = 0;
        while (sib && hops < 4) {
          hops += 1;
          if (sib.matches && sib.matches(thoughtSel)) {
            const txt = cleanThoughtNode(sib);
            if (txt) return txt;
          }
          const inSib = collectFrom(sib);
          if (inSib) return inSib;
          sib = sib.previousElementSibling;
        }
      }
      const root = doc || (typeof document !== 'undefined' ? document : null);
      if (!root) return '';
      if (turnEl) {
        const turns = this.findModelTurns(root);
        if (turns.length && turns[turns.length - 1] !== turnEl) return '';
      }
      return this.extractActiveThoughtText(root);
    },
    extractActiveThoughtText(doc) {
      const root = doc || (typeof document !== 'undefined' ? document : null);
      if (!root || typeof root.querySelectorAll !== 'function') return '';
      const thoughtSel = '.ds-think-content, .ds-thinking-content, [data-testid="think-content"]';
      const nodes = [...root.querySelectorAll(thoughtSel)].filter(
        n => !(n.closest && n.closest('#rebound-autocontinue-host'))
      );
      if (!nodes.length) return '';
      const users = this.findUserTurns(root);
      const lastUser = users.length ? users[users.length - 1] : null;
      for (let i = nodes.length - 1; i >= 0; i--) {
        const node = nodes[i];
        if (lastUser && typeof lastUser.compareDocumentPosition === 'function') {
          const pos = lastUser.compareDocumentPosition(node);
          if ((pos & 2) && !(pos & 4)) continue;
        }
        try {
          const clone = typeof node.cloneNode === 'function' ? node.cloneNode(true) : null;
          if (clone && typeof clone.querySelectorAll === 'function') {
            clone.querySelectorAll(
              '.md-code-block-banner, .md-code-block-banner-wrap, .md-code-block-header, ' +
              '[class*="code-block-banner"], [class*="code-block-header"], [class*="code-header"], [class*="code-toolbar"], ' +
              '.rebound-dom-ui, button, [role="toolbar"]'
            ).forEach(n => n.remove());
            restoreDomReboundCallTags(clone);
          }
          const txt = String((clone || node).textContent || '').replace(/[ \t]+\n/g, '\n').trim();
          if (txt) return txt;
        } catch {
          const txt = String(node.textContent || '').trim();
          if (txt) return txt;
        }
      }
      return '';
    },
    hasPendingUnansweredUserTurn(doc) {
      const root = doc || document;
      if (this.detectRateLimit(root) || this.detectErrorText(root) || this.findRetryButton(root)) return false;
      const users = this.findUserTurns(root);
      if (!users.length) return false;
      const lastUser = users[users.length - 1];
      const models = this.findModelTurns(root);
      if (!models.length) return true;
      const lastModel = models[models.length - 1];
      if (typeof lastUser.compareDocumentPosition === 'function') {
        const pos = lastUser.compareDocumentPosition(lastModel);
        if (pos & 2) return true;
      }
      return false;
    },
    extractTurnText(turnEl) {
      if (!turnEl) return '';
      if (turnEl.dataset && turnEl.dataset.reboundRawText) {
        return String(turnEl.dataset.reboundRawText).trim();
      }
      try {
        const clone = turnEl.cloneNode(true);
        clone.querySelectorAll(
          '.ds-think-content, .ds-thinking-content, [data-testid="think-content"], ' +
          '.md-code-block-banner, .md-code-block-banner-wrap, .md-code-block-header, ' +
          '[class*="code-block-banner"], [class*="code-block-header"], [class*="code-header"], [class*="code-toolbar"], ' +
          '.rebound-dom-ui, button, [role="toolbar"]'
        ).forEach(n => n.remove());
        clone.querySelectorAll('[role="button"]').forEach(n => {
          const t = String(n.textContent || '');
          if (!t.includes('{') && !t.includes('<rebound_call')) n.remove();
        });
        restoreDomReboundCallTags(clone);
        wrapDomCodeProtocolTags(clone);
        return String(clone.textContent || '').replace(/\s+\n/g, '\n').trim();
      } catch {
        return String(turnEl.textContent || '').trim();
      }
    },
    findAllowButton() {
      return null;
    },
    findContinueButton(doc) {
      const root = doc || document;
      return findAnswerContinueButton(root, this, 'button, [role="button"]', b => {
        const lbl = cleanButtonLabel(b);
        const aria = String((b.getAttribute && (b.getAttribute('aria-label') || b.getAttribute('title'))) || '').trim();
        const re = /^(?:continue|continuer|continue generating|continuer la g\u00e9n\u00e9ration|continue response|continuer la r\u00e9ponse|keep generating|\u7ee7\u7eed|\u7ee7\u7eed\u751f\u6210|\u7ee7\u7eed\u56de\u7b54)$/i;
        return re.test(lbl) || (aria && re.test(aria));
      });
    },
    findConfirmButton() {
      return null;
    },
    findRetryButton(doc) {
      return findErrorScopedRetryButton(doc || document, this, {
        excludedTurnSelector: '.ds-markdown, [data-message-author-role="user"], .ds-user-message',
      });
    },
    detectErrorText(doc) {
      const root = doc || document;
      const els = root.querySelectorAll('[role="alert"], .ds-message-error, [data-testid*="error" i], [class*="error" i]');
      for (const el of els) {
        if (el.closest && el.closest('#rebound-autocontinue-host, .ds-markdown, [data-message-author-role="user"]')) continue;
        if (!isVisible(el)) continue;
        const txt = String(el.textContent || '').replace(/\s+/g, ' ').trim();
        if (txt && txt.length <= 260 && (isTransientErrorText(txt) || /server is busy|serveur.*occup[e\u00e9]|\u670d\u52a1\u5668\u7e41\u5fd9/i.test(txt))) {
          return txt;
        }
      }
      return '';
    },
    detectAccountRisk(doc, nowMs) {
      return detectAccountRiskInDoc(doc || document, '.ds-markdown, [data-message-author-role="assistant"], [data-message-author-role="user"]', nowMs, this);
    },
    detectRateLimit(doc, nowMs) {
      const root = doc || document;
      const isInsideTurn = el => Boolean(
        el && el.closest && el.closest('.ds-markdown, [data-message-author-role="assistant"], [data-message-author-role="user"]')
      );
      for (const sel of [
        '[role="alert"]',
        '[role="status"]',
        '.ds-message-error',
        '[class*="toast" i]',
        '[class*="notice" i]',
        '[class*="notification" i]',
        '[class*="limit" i]',
        '[class*="banner" i]',
        '[class*="warning" i]',
        '[class*="error" i]',
      ]) {
        for (const el of root.querySelectorAll(sel)) {
          if (!el || (el.closest && el.closest('#rebound-autocontinue-host')) || isInsideTurn(el) || !isVisible(el)) continue;
          const txt = String(el.textContent || '').replace(/\s+/g, ' ').trim();
          if (!txt || txt.length > 320) continue;
          const hit = parseRateLimitBanner(txt, nowMs) || parseFrequencyThrottle(txt, { nowMs });
          if (hit) return hit;
        }
      }
      // DeepSeek also renders "Messages trop frequentes. Veuillez reessayer plus tard." inline
      // right beneath the user bubble (either as the latest model turn or a sibling .ds-message).
      const models = this.findModelTurns(root);
      const lastM = models.length ? models[models.length - 1] : null;
      if (lastM) {
        const lt = this.extractTurnText(lastM);
        if (lt && lt.length <= 260) {
          const hit = parseTurnFrequencyThrottle(lt, { nowMs });
          if (hit) return hit;
        }
      }
      const users = this.findUserTurns(root);
      const lastU = users.length ? users[users.length - 1] : null;
      if (lastU) {
        const sibs = [
          lastU.nextElementSibling,
          lastU.parentElement && lastU.parentElement.nextElementSibling,
        ].filter(Boolean);
        for (const sib of sibs) {
          if (sib.closest && sib.closest('#rebound-autocontinue-host')) continue;
          if (!isVisible(sib)) continue;
          const st = String(sib.textContent || '').replace(/\s+/g, ' ').trim();
          if (st && st.length <= 260) {
            const hit = parseTurnFrequencyThrottle(st, { nowMs }) || parseRateLimitBanner(st, nowMs);
            if (hit) return hit;
          }
        }
      }
      return null;
    },
    detectConversationTitle(doc) {
      const root = doc || document;
      return String((root && root.title) || '').replace(/\s*[-|\u00b7]\s*DeepSeek\s*$/i, '').trim();
    },
    detectConnectorHints() {
      return '';
    },
    findComposer(doc) {
      const root = doc || document;
      const excluded = '#rebound-autocontinue-host, .ds-markdown, [data-message-author-role="assistant"], [data-message-author-role="user"], [role="dialog"], [role="alertdialog"], nav, aside, header';
      const selectors = [
        'textarea[placeholder*="DeepSeek" i]',
        'textarea[aria-label*="DeepSeek" i]',
        'textarea#chat-input',
        'textarea',
        'div[contenteditable="true"][role="textbox"]',
      ];
      for (const sel of selectors) {
        const matches = [...root.querySelectorAll(sel)].filter(e => !(e.closest && e.closest(excluded)) && isVisible(e));
        if (matches.length === 1) return matches[0];
        if (matches.length > 1) {
          matches.sort((a, b) => {
            const ba = typeof a.getBoundingClientRect === 'function' ? Number((a.getBoundingClientRect() || {}).bottom || 0) : 0;
            const bb = typeof b.getBoundingClientRect === 'function' ? Number((b.getBoundingClientRect() || {}).bottom || 0) : 0;
            return bb - ba;
          });
          return matches[0];
        }
      }
      return null;
    },
    getComposerSendState(doc) {
      const root = doc || document;
      if (this.isGenerating(root)) return 'unknown';
      if (this.findSendButton(root)) return 'enabled';
      const disabledSelectors = [
        'button[aria-label*="Send" i][disabled]',
        'button[aria-label*="Send" i][aria-disabled="true"]',
        'button[aria-label*="Envoyer" i][disabled]',
        'button[aria-label*="Envoyer" i][aria-disabled="true"]',
        '[role="button"][aria-disabled="true"]',
        'button[data-testid="send-button"][disabled]',
        'button[data-testid="send-button"][aria-disabled="true"]',
      ];
      for (const sel of disabledSelectors) {
        const btn = [...root.querySelectorAll(sel)].find(b => !(b.closest && b.closest('#rebound-autocontinue-host')) && isVisible(b) && !isDeepSeekControlExcluded(b));
        if (btn) return 'disabled';
      }
      return 'unknown';
    },
    findComposerZone(doc) {
      const root = doc || document;
      const comp = this.findComposer(root);
      if (!comp) return null;
      const zone = comp.closest && comp.closest('form, [class*="chat-input" i], [class*="composer" i], [class*="input-wrapper" i]');
      if (zone && !zone.querySelector('.ds-markdown, [data-message-author-role="assistant"], [data-message-author-role="user"]')) return zone;
      return (comp.parentElement && comp.parentElement.parentElement) || comp.parentElement || comp;
    },
    inspectComposerAttachment(doc) {
      const root = doc || document;
      const none = { attached: false, source: 'none', detail: '' };
      const zone = this.findComposerZone(root);
      if (!zone || typeof zone.querySelectorAll !== 'function') return none;
      const ignore = el => !el || !isVisible(el) || Boolean(
        el.closest && el.closest('#rebound-autocontinue-host, .ds-markdown, [data-message-author-role="assistant"], [data-message-author-role="user"], nav, header, aside')
      );
      for (const sel of ['button[aria-label*="Remove" i]', 'button[aria-label*="Delete" i]', 'button[aria-label*="Supprimer" i]', 'button[aria-label*="Retirer" i]', '[class*="file-item" i] button', '[class*="attachment" i] button']) {
        for (const n of [...zone.querySelectorAll(sel)]) {
          if (ignore(n)) continue;
          const lbl = String((n.getAttribute && n.getAttribute('aria-label')) || cleanButtonLabel(n) || 'Remove attachment').trim();
          if (/\b(?:send|envoyer|attach|upload|add|ajouter|joindre|search|deepthink)\b/i.test(lbl)) continue;
          return { attached: true, source: 'remove_button', detail: lbl.slice(0, 64) };
        }
      }
      for (const sel of ['img[src^="blob:"]', 'img[src^="data:image/"]', '[class*="file-item" i]', '[class*="attachment-preview" i]']) {
        for (const n of [...zone.querySelectorAll(sel)]) {
          if (ignore(n)) continue;
          if (n.tagName === 'IMG' && /^data:image\/svg\+xml/i.test(String((n.getAttribute && n.getAttribute('src')) || ''))) continue;
          return { attached: true, source: 'preview_media', detail: 'staged attachment' };
        }
      }
      return none;
    },
    hasComposerAttachment(doc) {
      return Boolean(this.inspectComposerAttachment(doc).attached);
    },
    findSendButton(doc) {
      const root = doc || document;
      const isUsable = b => b && !(b.closest && b.closest('#rebound-autocontinue-host, .ds-markdown, [data-message-author-role="assistant"], [data-message-author-role="user"]')) && isVisible(b) && !b.disabled && (!b.getAttribute || b.getAttribute('aria-disabled') !== 'true') && !isDeepSeekControlExcluded(b);
      const selectors = [
        'button[aria-label*="Send" i]',
        'button[aria-label*="Envoyer" i]',
        '[role="button"][aria-label*="Send" i]',
        '[role="button"][aria-label*="Envoyer" i]',
        'button[data-testid="send-button"]',
        'button[type="submit"]',
      ];
      for (const sel of selectors) {
        const hit = [...root.querySelectorAll(sel)].find(isUsable);
        if (hit) return hit;
      }
      const zone = this.findComposerZone(root);
      if (zone && typeof zone.querySelectorAll === 'function') {
        const cands = [...zone.querySelectorAll('button, [role="button"]')].filter(isUsable);
        if (cands.length) {
          cands.sort((a, b) => {
            const ra = typeof a.getBoundingClientRect === 'function' ? Number((a.getBoundingClientRect() || {}).right || 0) : 0;
            const rb = typeof b.getBoundingClientRect === 'function' ? Number((b.getBoundingClientRect() || {}).right || 0) : 0;
            return rb - ra;
          });
          return cands[0];
        }
      }
      return null;
    },
    async submitPrompt(doc, text, opts) {
      const root = doc || document;
      if (this.isGenerating(root)) return { ok: false, reason: 'Model is currently generating' };
      const composer = this.findComposer(root);
      if (!composer) return { ok: false, reason: 'DeepSeek composer not found' };
      const allowNonEmpty = Boolean(opts && opts.allowNonEmpty);
      const allowStaleOnly = Boolean(opts && opts.allowStaleOnly);
      const allowAttachments = Boolean(opts && opts.allowAttachments);
      const lastSubmittedPrompt = String((opts && opts.lastSubmittedPrompt) || '');
      const extraStaleList = Array.isArray(opts && opts.autoInjectedPrompts) ? opts.autoInjectedPrompts : [];
      if (!allowAttachments && typeof this.hasComposerAttachment === 'function' && this.hasComposerAttachment(root)) {
        return { ok: false, hasUserAttachment: true, reason: 'User attachment present in composer' };
      }
      const existing = getEditableText(composer);
      if (existing && (!allowNonEmpty || (allowStaleOnly && !isStaleAutoContinueText(existing, text, lastSubmittedPrompt, extraStaleList)))) {
        return { ok: false, hasUserDraft: true, reason: allowStaleOnly ? 'User draft present in composer' : 'Composer already has unsent text' };
      }
      const initialUserCount = typeof this.findUserTurns === 'function' ? this.findUserTurns(root).length : 0;
      const initialModelCount = typeof this.findModelTurns === 'function' ? this.findModelTurns(root).length : 0;
      const didSubmitTakeEffect = () => {
        if (this.isGenerating(root)) return true;
        if (!getEditableText(composer)) return true;
        if (typeof this.findUserTurns === 'function' && this.findUserTurns(root).length > initialUserCount) return true;
        if (typeof this.findModelTurns === 'function' && this.findModelTurns(root).length > initialModelCount) return true;
        return false;
      };
      if (typeof composer.focus === 'function') composer.focus();
      if (composer.tagName === 'TEXTAREA' || composer.tagName === 'INPUT') {
        let applied = false;
        try {
          const proto = composer.tagName === 'TEXTAREA'
            ? (typeof HTMLTextAreaElement !== 'undefined' && HTMLTextAreaElement.prototype)
            : (typeof HTMLInputElement !== 'undefined' && HTMLInputElement.prototype);
          const desc = proto ? Object.getOwnPropertyDescriptor(proto, 'value') : null;
          if (desc && typeof desc.set === 'function') {
            desc.set.call(composer, text);
            applied = true;
          }
        } catch { /* fallback below */ }
        if (!applied) composer.value = text;
        composer.dispatchEvent(new Event('input', { bubbles: true }));
        composer.dispatchEvent(new Event('change', { bubbles: true }));
      } else {
        composer.textContent = text;
        composer.dispatchEvent(new Event('input', { bubbles: true }));
      }
      await bgSleep(120);
      const actualNow = getEditableText(composer);
      if (actualNow && normalizeForCompare(actualNow) !== normalizeForCompare(text)) {
        return { ok: false, reason: 'Composer text mismatch before send (aborted to prevent duplicate)' };
      }
      const sendBtn = this.findSendButton(root);
      if (sendBtn) {
        sendBtn.click();
        const clickEnd = Date.now() + 450;
        while (Date.now() < clickEnd) {
          await bgSleep(45);
          if (didSubmitTakeEffect()) return { ok: true };
        }
      }
      if (typeof KeyboardEvent === 'function') {
        if (typeof composer.focus === 'function') composer.focus();
        composer.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', code: 'Enter', keyCode: 13, which: 13, bubbles: true, cancelable: true }));
        const enterEnd = Date.now() + 350;
        while (Date.now() < enterEnd) {
          await bgSleep(45);
          if (didSubmitTakeEffect()) return { ok: true };
        }
      }
      if (typeof window !== 'undefined' && typeof window.__reboundCdpSend === 'function') {
        if (typeof composer.focus === 'function') composer.focus();
        await window.__reboundCdpSend({ type: 'CDP_DISPATCH_ENTER', ctrlKey: false }).catch(() => {});
        const cdpEnd = Date.now() + 500;
        while (Date.now() < cdpEnd) {
          await bgSleep(45);
          if (didSubmitTakeEffect()) return { ok: true };
        }
      }
      return sendBtn
        ? { ok: false, reason: 'Send click and Enter did not submit prompt' }
        : { ok: false, reason: 'Send button not found' };
    },
  });

  function detectQwenWebSearchActive(doc) {
    const root = doc || (typeof document !== 'undefined' ? document : null);
    if (!root || typeof root.querySelectorAll !== 'function') return false;
    const btns = [...root.querySelectorAll('button, [role="button"], [aria-pressed]')];
    for (const b of btns) {
      if (!b || (b.closest && b.closest('#rebound-autocontinue-host, .response-message-content, [data-message-author-role="assistant"], [data-message-author-role="user"]'))) continue;
      if (!isVisible(b)) continue;
      const lbl = `${cleanButtonLabel(b)} ${(b.getAttribute && b.getAttribute('aria-label')) || ''} ${(b.getAttribute && b.getAttribute('title')) || ''}`.replace(/\s+/g, ' ').trim();
      if (!/\b(?:search|web\s*search|recherche|rechercher)\b|\u8054\u7f51\u641c\u7d22/i.test(lbl)) continue;
      const pressed = String((b.getAttribute && b.getAttribute('aria-pressed')) || '').toLowerCase();
      const dataState = String((b.getAttribute && b.getAttribute('data-state')) || '').toLowerCase();
      const ariaChecked = String((b.getAttribute && b.getAttribute('aria-checked')) || '').toLowerCase();
      if (pressed === 'true' || ariaChecked === 'true' || dataState === 'on' || dataState === 'checked' || dataState === 'active') {
        return true;
      }
      const cls = String(b.className || '');
      if (/\b(?:selected|active|checked|is-active|ant-btn-primary)\b/i.test(cls)) {
        return true;
      }
    }
    return false;
  }

  function isQwenControlExcluded(el) {
    const lbl = `${cleanButtonLabel(el)} ${(el.getAttribute && el.getAttribute('aria-label')) || ''} ${(el.getAttribute && el.getAttribute('title')) || ''}`.replace(/\s+/g, ' ').trim();
    if (/(?:\bthinking\b|\bthink\b|raisonnement|\bsearch\b|web\s*search|recherch|attach|upload|joindre|dictat|micro|voice|speech|voix|stop|arr\u00eater|retry|r\u00e9essayer|artifact|image\s*gen|video|\u6df1\u5ea6\u601d\u8003|\u8054\u7f51\u641c\u7d22|\u505c\u6b62)/i.test(lbl)) {
      return true;
    }
    if (el.getAttribute && el.getAttribute('aria-pressed') !== null) return true;
    return false;
  }

  registerAdapter('qwen', {
    label: 'Qwen',
    supportsProjectSelector: true,
    supportsToolBridge: true,
    supportsAllowPrompts: false,
    supportsQuotaMonitor: false,
    defaultResultBudgetChars: 28000,
    contextWindowTokens: 128000,
    newChatUrl: 'https://chat.qwen.ai/',
    matchesHost(host) {
      return host === 'chat.qwen.ai' || host.endsWith('.chat.qwen.ai');
    },
    isLoginPage() {
      const p = typeof location !== 'undefined' ? String(location.pathname || '').toLowerCase() : '';
      return /\/(?:auth|login|sign[_-]?in|register)\b/.test(p);
    },
    detectWebToolsActive(doc) {
      return detectQwenWebSearchActive(doc);
    },
    findStopButton(doc) {
      const root = doc || document;
      const selectors = [
        '.message-input-right-button-stop',
        'button[aria-label*="Stop" i]',
        'button[aria-label*="Arr\u00eater" i]',
        '[role="button"][aria-label*="Stop" i]',
        'button[data-testid*="stop" i]',
      ];
      for (const sel of selectors) {
        for (const btn of root.querySelectorAll(sel)) {
          if (btn.closest && btn.closest('#rebound-autocontinue-host, .response-message-content, [data-message-author-role="assistant"], [data-message-author-role="user"]')) continue;
          if (btn.disabled || (btn.getAttribute && btn.getAttribute('aria-disabled') === 'true') || !isVisible(btn)) continue;
          const lbl = `${cleanButtonLabel(btn)} ${(btn.getAttribute && btn.getAttribute('aria-label')) || ''}`.toLowerCase();
          if (isNonGenerationStopLabel(lbl)) continue;
          return btn;
        }
      }
      for (const btn of root.querySelectorAll('button, [role="button"]')) {
        if (btn.closest && btn.closest('#rebound-autocontinue-host, .response-message-content, [data-message-author-role="assistant"], [data-message-author-role="user"]')) continue;
        if (btn.disabled || (btn.getAttribute && btn.getAttribute('aria-disabled') === 'true') || !isVisible(btn)) continue;
        const lbl = cleanButtonLabel(btn);
        if (/^(?:stop|stop generating|arr\u00eater|arr\u00eater la g\u00e9n\u00e9ration|\u505c\u6b62|\u505c\u6b62\u751f\u6210)$/i.test(lbl)) {
          return btn;
        }
      }
      return null;
    },
    isGenerating(doc) {
      const root = doc || document;
      if (this.findStopButton(root)) return true;
      const streamingNodes = root.querySelectorAll('[data-is-streaming="true"], .qwen-chat-loading, .typing-indicator');
      for (const streaming of streamingNodes) {
        if (streaming.closest && streaming.closest('#rebound-autocontinue-host, nav, aside, [role="navigation"], [class*="sidebar" i], [class*="history" i]')) continue;
        if (isVisible(streaming)) return true;
      }
      return false;
    },
    findModelTurns(doc) {
      const root = doc || document;
      const phaseAnswers = [...root.querySelectorAll('.response-message-content.phase-answer')].filter(
        el => !(el.closest && el.closest('#rebound-autocontinue-host, [class*="thinking-status"], [class*="think-content"]'))
      );
      if (phaseAnswers.length) {
        return phaseAnswers.filter(el => !phaseAnswers.some(other => other !== el && other.contains && other.contains(el)));
      }
      const raw = [...root.querySelectorAll(
        '.response-message-content, [data-message-author-role="assistant"], [class*="assistant-message"]'
      )].filter(el => !(el.closest && el.closest('#rebound-autocontinue-host, .qwen-chat-thinking-status-card-title-text, [class*="thinking-status"], [class*="think-content"]')));
      return raw.filter(el => !raw.some(other => other !== el && other.contains && other.contains(el)));
    },
    findUserTurns(doc) {
      const root = doc || document;
      const direct = [...root.querySelectorAll(
        '[data-message-author-role="user"], .chat-user-message, .user-message-content, [class*="user-message"]'
      )].filter(el => !(el.closest && el.closest('#rebound-autocontinue-host, .response-message-content')));
      return direct.filter(el => !direct.some(other => other !== el && other.contains && other.contains(el)));
    },
    extractThoughtText(turnEl, doc) {
      const thoughtSel = '[class*="think-content"], [class*="thinking-content"], [data-testid="think-content"]';
      const cleanThoughtNode = node => {
        if (!node) return '';
        try {
          const clone = typeof node.cloneNode === 'function' ? node.cloneNode(true) : null;
          if (!clone) return String(node.textContent || '').trim();
          if (typeof clone.querySelectorAll === 'function') {
            clone.querySelectorAll(
              '.qwen-chat-thinking-status-card-title-text, .qwen-markdown-code-header, ' +
              '[class*="code-block-banner"], [class*="code-block-header"], [class*="code-header"], [class*="code-toolbar"], ' +
              '.rebound-dom-ui, button, [role="toolbar"]'
            ).forEach(n => n.remove());
          }
          restoreDomReboundCallTags(clone);
          return String(clone.textContent || '').replace(/[ \t]+\n/g, '\n').trim();
        } catch {
          return String(node.textContent || '').trim();
        }
      };
      const collectFrom = container => {
        if (!container || typeof container.querySelectorAll !== 'function') return '';
        const nodes = [...container.querySelectorAll(thoughtSel)].filter(
          n => !(n.closest && n.closest('#rebound-autocontinue-host'))
        );
        if (!nodes.length) return '';
        return nodes.map(cleanThoughtNode).filter(Boolean).join('\n\n').trim();
      };
      if (turnEl) {
        const direct = collectFrom(turnEl);
        if (direct) return direct;
        const msgBox = turnEl.closest
          ? turnEl.closest('[data-message-author-role="assistant"], [class*="assistant-message"], .response-message-content')
          : null;
        if (msgBox) {
          const inBox = collectFrom(msgBox);
          if (inBox) return inBox;
        }
        let sib = turnEl.previousElementSibling;
        let hops = 0;
        while (sib && hops < 4) {
          hops += 1;
          if (sib.matches && sib.matches(thoughtSel)) {
            const txt = cleanThoughtNode(sib);
            if (txt) return txt;
          }
          const inSib = collectFrom(sib);
          if (inSib) return inSib;
          sib = sib.previousElementSibling;
        }
      }
      const root = doc || (typeof document !== 'undefined' ? document : null);
      if (!root) return '';
      if (turnEl) {
        const turns = this.findModelTurns(root);
        if (turns.length && turns[turns.length - 1] !== turnEl) return '';
      }
      return this.extractActiveThoughtText(root);
    },
    extractActiveThoughtText(doc) {
      const root = doc || (typeof document !== 'undefined' ? document : null);
      if (!root || typeof root.querySelectorAll !== 'function') return '';
      const thoughtSel = '[class*="think-content"], [class*="thinking-content"], [data-testid="think-content"]';
      const nodes = [...root.querySelectorAll(thoughtSel)].filter(
        n => !(n.closest && n.closest('#rebound-autocontinue-host'))
      );
      if (!nodes.length) return '';
      const users = this.findUserTurns(root);
      const lastUser = users.length ? users[users.length - 1] : null;
      for (let i = nodes.length - 1; i >= 0; i--) {
        const node = nodes[i];
        if (lastUser && typeof lastUser.compareDocumentPosition === 'function') {
          const pos = lastUser.compareDocumentPosition(node);
          if ((pos & 2) && !(pos & 4)) continue;
        }
        try {
          const clone = typeof node.cloneNode === 'function' ? node.cloneNode(true) : null;
          if (clone && typeof clone.querySelectorAll === 'function') {
            clone.querySelectorAll(
              '.qwen-chat-thinking-status-card-title-text, .qwen-markdown-code-header, ' +
              '[class*="code-block-banner"], [class*="code-block-header"], [class*="code-header"], [class*="code-toolbar"], ' +
              '.rebound-dom-ui, button, [role="toolbar"]'
            ).forEach(n => n.remove());
            restoreDomReboundCallTags(clone);
          }
          const txt = String((clone || node).textContent || '').replace(/[ \t]+\n/g, '\n').trim();
          if (txt) return txt;
        } catch {
          const txt = String(node.textContent || '').trim();
          if (txt) return txt;
        }
      }
      return '';
    },
    hasPendingUnansweredUserTurn(doc) {
      const root = doc || document;
      if (this.detectRateLimit(root) || this.detectErrorText(root) || this.findRetryButton(root)) return false;
      const users = this.findUserTurns(root);
      if (!users.length) return false;
      const lastUser = users[users.length - 1];
      const models = this.findModelTurns(root);
      if (!models.length) return true;
      const lastModel = models[models.length - 1];
      if (typeof lastUser.compareDocumentPosition === 'function') {
        const pos = lastUser.compareDocumentPosition(lastModel);
        if (pos & 2) return true;
      }
      return false;
    },
    extractTurnText(turnEl) {
      if (!turnEl) return '';
      if (turnEl.dataset && turnEl.dataset.reboundRawText) {
        return String(turnEl.dataset.reboundRawText).trim();
      }
      try {
        const clone = turnEl.cloneNode(true);
        clone.querySelectorAll(
          '.qwen-chat-thinking-status-card-title-text, [class*="thinking-status"], [class*="think-content"], ' +
          '.qwen-markdown-code-header, [class*="code-block-banner"], [class*="code-block-header"], [class*="code-header"], [class*="code-toolbar"], ' +
          '.rebound-dom-ui, button, [role="toolbar"]'
        ).forEach(n => n.remove());
        clone.querySelectorAll('[role="button"]').forEach(n => {
          const t = String(n.textContent || '');
          if (!t.includes('{') && !t.includes('<rebound_call')) n.remove();
        });
        restoreDomReboundCallTags(clone);
        wrapDomCodeProtocolTags(clone);
        return String(clone.textContent || '').replace(/\s+\n/g, '\n').trim();
      } catch {
        return String(turnEl.textContent || '').trim();
      }
    },
    findAllowButton() {
      return null;
    },
    findContinueButton(doc) {
      const root = doc || document;
      return findAnswerContinueButton(root, this, 'button, [role="button"]', b => {
        const lbl = cleanButtonLabel(b);
        const aria = String((b.getAttribute && (b.getAttribute('aria-label') || b.getAttribute('title'))) || '').trim();
        const re = /^(?:continue|continuer|continue generating|continuer la g\u00e9n\u00e9ration|continue response|continuer la r\u00e9ponse|keep generating|\u7ee7\u7eed|\u7ee7\u7eed\u751f\u6210|\u7ee7\u7eed\u56de\u7b54)$/i;
        return re.test(lbl) || (aria && re.test(aria));
      });
    },
    findConfirmButton() {
      return null;
    },
    findRetryButton(doc) {
      return findErrorScopedRetryButton(doc || document, this, {
        excludedTurnSelector: '.response-message-content, [data-message-author-role="user"], .chat-user-message, .user-message-content',
      });
    },
    detectErrorText(doc) {
      const root = doc || document;
      const els = root.querySelectorAll('[role="alert"], [class*="error" i], [data-testid*="error" i]');
      for (const el of els) {
        if (el.closest && el.closest('#rebound-autocontinue-host, .response-message-content, [data-message-author-role="user"]')) continue;
        if (!isVisible(el)) continue;
        const txt = String(el.textContent || '').replace(/\s+/g, ' ').trim();
        if (txt && txt.length <= 260 && (isTransientErrorText(txt) || /server is busy|service unavailable|network error|\u670d\u52a1\u5668\u7e41\u5fd9/i.test(txt))) {
          return txt;
        }
      }
      return '';
    },
    detectAccountRisk(doc, nowMs) {
      return detectAccountRiskInDoc(doc || document, '.response-message-content, [data-message-author-role="assistant"], [data-message-author-role="user"]', nowMs, this);
    },
    detectRateLimit(doc, nowMs) {
      const root = doc || document;
      const isInsideTurn = el => Boolean(
        el && el.closest && el.closest('.response-message-content, [data-message-author-role="assistant"], [data-message-author-role="user"]')
      );
      for (const sel of [
        '[role="alert"]',
        '[role="status"]',
        '[class*="toast" i]',
        '[class*="notice" i]',
        '[class*="notification" i]',
        '[class*="limit" i]',
        '[class*="banner" i]',
        '[class*="warning" i]',
        '[class*="error" i]',
      ]) {
        for (const el of root.querySelectorAll(sel)) {
          if (!el || (el.closest && el.closest('#rebound-autocontinue-host')) || isInsideTurn(el) || !isVisible(el)) continue;
          const txt = String(el.textContent || '').replace(/\s+/g, ' ').trim();
          if (!txt || txt.length > 320) continue;
          const hit = parseRateLimitBanner(txt, nowMs) || parseFrequencyThrottle(txt, { nowMs });
          if (hit) return hit;
        }
      }
      const models = this.findModelTurns(root);
      const lastM = models.length ? models[models.length - 1] : null;
      if (lastM) {
        const lt = this.extractTurnText(lastM);
        if (lt && lt.length <= 260) {
          const hit = parseTurnFrequencyThrottle(lt, { nowMs });
          if (hit) return hit;
        }
      }
      return null;
    },
    detectConversationTitle(doc) {
      const root = doc || document;
      return String((root && root.title) || '').replace(/\s*[-|\u00b7]\s*Qwen(?:\s*Chat)?\s*$/i, '').trim();
    },
    detectConnectorHints() {
      return '';
    },
    findComposer(doc) {
      const root = doc || document;
      const excluded = '#rebound-autocontinue-host, .response-message-content, [data-message-author-role="assistant"], [data-message-author-role="user"], [role="dialog"], [role="alertdialog"], nav, aside, header';
      const selectors = [
        'textarea.message-input-textarea',
        'textarea[placeholder*="Qwen" i]',
        'textarea[aria-label*="Qwen" i]',
        'textarea',
        'div[contenteditable="true"][role="textbox"]',
      ];
      for (const sel of selectors) {
        const matches = [...root.querySelectorAll(sel)].filter(e => !(e.closest && e.closest(excluded)) && isVisible(e));
        if (matches.length === 1) return matches[0];
        if (matches.length > 1) {
          matches.sort((a, b) => {
            const ba = typeof a.getBoundingClientRect === 'function' ? Number((a.getBoundingClientRect() || {}).bottom || 0) : 0;
            const bb = typeof b.getBoundingClientRect === 'function' ? Number((b.getBoundingClientRect() || {}).bottom || 0) : 0;
            return bb - ba;
          });
          return matches[0];
        }
      }
      return null;
    },
    getComposerSendState(doc) {
      const root = doc || document;
      if (this.isGenerating(root)) return 'unknown';
      if (this.findSendButton(root)) return 'enabled';
      const disabledSelectors = [
        '.message-input-right-button-send[disabled]',
        '.message-input-right-button-send[aria-disabled="true"]',
        'button[aria-label*="Send" i][disabled]',
        'button[aria-label*="Envoyer" i][disabled]',
        'button[type="submit"][disabled]',
      ];
      for (const sel of disabledSelectors) {
        const btn = [...root.querySelectorAll(sel)].find(b => !(b.closest && b.closest('#rebound-autocontinue-host')) && isVisible(b) && !isQwenControlExcluded(b));
        if (btn) return 'disabled';
      }
      return 'unknown';
    },
    findComposerZone(doc) {
      const root = doc || document;
      const comp = this.findComposer(root);
      if (!comp) return null;
      const zone = comp.closest && comp.closest('form, [class*="message-input" i], [class*="chat-input" i], [class*="composer" i], [class*="input-wrapper" i]');
      if (zone && !zone.querySelector('.response-message-content, [data-message-author-role="assistant"], [data-message-author-role="user"]')) return zone;
      return (comp.parentElement && comp.parentElement.parentElement) || comp.parentElement || comp;
    },
    inspectComposerAttachment(doc) {
      const root = doc || document;
      const none = { attached: false, source: 'none', detail: '' };
      const zone = this.findComposerZone(root);
      if (!zone || typeof zone.querySelectorAll !== 'function') return none;
      const ignore = el => !el || !isVisible(el) || Boolean(
        el.closest && el.closest('#rebound-autocontinue-host, .response-message-content, [data-message-author-role="assistant"], [data-message-author-role="user"], nav, header, aside')
      );
      for (const sel of ['button[aria-label*="Remove" i]', 'button[aria-label*="Delete" i]', 'button[aria-label*="Supprimer" i]', '[class*="file-item" i] button', '[class*="attachment" i] button']) {
        for (const n of [...zone.querySelectorAll(sel)]) {
          if (ignore(n)) continue;
          const lbl = String((n.getAttribute && n.getAttribute('aria-label')) || cleanButtonLabel(n) || 'Remove attachment').trim();
          if (/\b(?:send|envoyer|attach|upload|add|ajouter|joindre|search|think)\b/i.test(lbl)) continue;
          return { attached: true, source: 'remove_button', detail: lbl.slice(0, 64) };
        }
      }
      for (const sel of ['img[src^="blob:"]', 'img[src^="data:image/"]', '[class*="file-item" i]', '[class*="attachment-preview" i]']) {
        for (const n of [...zone.querySelectorAll(sel)]) {
          if (ignore(n)) continue;
          if (n.tagName === 'IMG' && /^data:image\/svg\+xml/i.test(String((n.getAttribute && n.getAttribute('src')) || ''))) continue;
          return { attached: true, source: 'preview_media', detail: 'staged attachment' };
        }
      }
      return none;
    },
    hasComposerAttachment(doc) {
      return Boolean(this.inspectComposerAttachment(doc).attached);
    },
    findSendButton(doc) {
      const root = doc || document;
      const isUsable = b => b && !(b.closest && b.closest('#rebound-autocontinue-host, .response-message-content, [data-message-author-role="assistant"], [data-message-author-role="user"]')) && isVisible(b) && !b.disabled && (!b.getAttribute || b.getAttribute('aria-disabled') !== 'true') && !isQwenControlExcluded(b);
      const selectors = [
        '.message-input-right-button-send',
        'button[aria-label*="Send" i]',
        'button[aria-label*="Envoyer" i]',
        '[role="button"][aria-label*="Send" i]',
        'button[data-testid="send-button"]',
        'button[type="submit"]',
      ];
      for (const sel of selectors) {
        const hit = [...root.querySelectorAll(sel)].find(isUsable);
        if (hit) return hit;
      }
      const zone = this.findComposerZone(root);
      if (zone && typeof zone.querySelectorAll === 'function') {
        const cands = [...zone.querySelectorAll('button, [role="button"]')].filter(isUsable);
        if (cands.length) {
          cands.sort((a, b) => {
            const ra = typeof a.getBoundingClientRect === 'function' ? Number((a.getBoundingClientRect() || {}).right || 0) : 0;
            const rb = typeof b.getBoundingClientRect === 'function' ? Number((b.getBoundingClientRect() || {}).right || 0) : 0;
            return rb - ra;
          });
          return cands[0];
        }
      }
      return null;
    },
    async submitPrompt(doc, text, opts) {
      const root = doc || document;
      if (this.isGenerating(root)) return { ok: false, reason: 'Model is currently generating' };
      const composer = this.findComposer(root);
      if (!composer) return { ok: false, reason: 'Qwen composer not found' };
      const allowNonEmpty = Boolean(opts && opts.allowNonEmpty);
      const allowStaleOnly = Boolean(opts && opts.allowStaleOnly);
      const allowAttachments = Boolean(opts && opts.allowAttachments);
      const lastSubmittedPrompt = String((opts && opts.lastSubmittedPrompt) || '');
      const extraStaleList = Array.isArray(opts && opts.autoInjectedPrompts) ? opts.autoInjectedPrompts : [];
      if (!allowAttachments && typeof this.hasComposerAttachment === 'function' && this.hasComposerAttachment(root)) {
        return { ok: false, hasUserAttachment: true, reason: 'User attachment present in composer' };
      }
      const existing = getEditableText(composer);
      if (existing && (!allowNonEmpty || (allowStaleOnly && !isStaleAutoContinueText(existing, text, lastSubmittedPrompt, extraStaleList)))) {
        return { ok: false, hasUserDraft: true, reason: allowStaleOnly ? 'User draft present in composer' : 'Composer already has unsent text' };
      }
      const initialUserCount = typeof this.findUserTurns === 'function' ? this.findUserTurns(root).length : 0;
      const initialModelCount = typeof this.findModelTurns === 'function' ? this.findModelTurns(root).length : 0;
      const didSubmitTakeEffect = () => {
        if (this.isGenerating(root)) return true;
        if (!getEditableText(composer)) return true;
        if (typeof this.findUserTurns === 'function' && this.findUserTurns(root).length > initialUserCount) return true;
        if (typeof this.findModelTurns === 'function' && this.findModelTurns(root).length > initialModelCount) return true;
        return false;
      };
      if (typeof composer.focus === 'function') composer.focus();
      if (composer.tagName === 'TEXTAREA' || composer.tagName === 'INPUT') {
        let applied = false;
        try {
          const proto = composer.tagName === 'TEXTAREA'
            ? (typeof HTMLTextAreaElement !== 'undefined' && HTMLTextAreaElement.prototype)
            : (typeof HTMLInputElement !== 'undefined' && HTMLInputElement.prototype);
          const desc = proto ? Object.getOwnPropertyDescriptor(proto, 'value') : null;
          if (desc && typeof desc.set === 'function') {
            desc.set.call(composer, text);
            applied = true;
          }
        } catch { /* fallback below */ }
        if (!applied) composer.value = text;
        composer.dispatchEvent(new Event('input', { bubbles: true }));
        composer.dispatchEvent(new Event('change', { bubbles: true }));
      } else {
        composer.textContent = text;
        composer.dispatchEvent(new Event('input', { bubbles: true }));
      }
      await bgSleep(120);
      const actualNow = getEditableText(composer);
      if (actualNow && normalizeForCompare(actualNow) !== normalizeForCompare(text)) {
        return { ok: false, reason: 'Composer text mismatch before send (aborted to prevent duplicate)' };
      }
      const sendBtn = this.findSendButton(root);
      if (sendBtn) {
        sendBtn.click();
        const clickEnd = Date.now() + 450;
        while (Date.now() < clickEnd) {
          await bgSleep(45);
          if (didSubmitTakeEffect()) return { ok: true };
        }
      }
      if (typeof KeyboardEvent === 'function') {
        if (typeof composer.focus === 'function') composer.focus();
        composer.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', code: 'Enter', keyCode: 13, which: 13, bubbles: true, cancelable: true }));
        const enterEnd = Date.now() + 350;
        while (Date.now() < enterEnd) {
          await bgSleep(45);
          if (didSubmitTakeEffect()) return { ok: true };
        }
      }
      if (typeof window !== 'undefined' && typeof window.__reboundCdpSend === 'function') {
        if (typeof composer.focus === 'function') composer.focus();
        await window.__reboundCdpSend({ type: 'CDP_DISPATCH_ENTER', ctrlKey: false }).catch(() => {});
        const cdpEnd = Date.now() + 500;
        while (Date.now() < cdpEnd) {
          await bgSleep(45);
          if (didSubmitTakeEffect()) return { ok: true };
        }
      }
      return sendBtn
        ? { ok: false, reason: 'Send click and Enter did not submit prompt' }
        : { ok: false, reason: 'Send button not found' };
    },
  });

  function formatPillSummary(st) {
    const s = st || {};
    const max = normalizeTurnCap(s.maxConsecutive, DEFAULT_CONFIG.maxConsecutive);
    const maxLbl = formatTurnCap(max);
    const count = Number(s.consecutiveCount || 0);
    const isSafe = Boolean(s.safeMode);
    if (!s.enabled) {
      if (s.pausedByManualStop || s.status === 'paused_manual_stop') {
        return {
          label: isSafe ? 'Rebound · Safe PAUSE' : 'Rebound · Auto PAUSE',
          shortState: 'Stop',
          quickAction: 'ON',
          tooltip: s.statusReason
            ? `${isSafe ? 'Safe mode' : 'Auto-Continue'} paused — ${s.statusReason}`
            : `${isSafe ? 'Safe mode' : 'Auto-Continue'} paused after manual Stop — send a message to resume automatically or click ON`,
        };
      }
      return {
        label: isSafe ? 'Rebound · Safe OFF' : 'Rebound · Auto OFF',
        shortState: '',
        quickAction: 'ON',
        tooltip: s.statusReason
          ? `${isSafe ? 'Safe mode' : 'Auto-Continue'} OFF — ${s.statusReason}`
          : `${isSafe ? 'Safe mode (Native)' : 'Auto-Continue'} OFF — click ON to enable`,
      };
    }
    const delayRemSec = s.status === 'cooldown' && Number(s.delayUntil || 0) > 0
      ? Math.max(1, Math.ceil((Number(s.delayUntil) - Date.now()) / 1000))
      : 0;
    const safeKind = s.safePending && s.safePending.buttonKind ? String(s.safePending.buttonKind) : '';
    const safeTag = safeKind === 'allow'
      ? 'Safe · Allow'
      : safeKind === 'continue'
        ? 'Safe · Cont'
        : safeKind === 'confirm'
          ? 'Safe · Confirm'
          : safeKind === 'retry'
            ? 'Safe · Retry'
            : safeKind === 'attach'
              ? 'Safe · Attach'
              : safeKind === 'send'
                ? 'Safe · Send'
                : 'Safe';
    const shortState = s.status === 'safe_pending'
      ? safeTag
      : s.status === 'allowing'
      ? 'Allow'
      : s.status === 'attaching'
        ? 'Attach'
        : s.status === 'extracting'
          ? 'Extract'
          : s.status === 'generating' || s.status === 'awaiting_response'
            ? (s.queuedDraftSig ? 'Live · Queued' : 'Live')
        : s.status === 'composer_queued'
          ? 'Queued'
        : s.status === 'composer_attachment' || s.status === 'composer_draft'
          ? (Number(s.idleDraftRemainingSec || 0) > 0
            ? `Draft ${Math.max(1, Math.ceil(Number(s.idleDraftRemainingSec)))}s`
            : 'Draft')
        : s.status === 'mcp_busy'
          ? 'Busy'
          : s.status === 'cooldown'
            ? (s.delayIsRateLimit
              ? (s.delayResetLabel ? `Limit ${s.delayResetLabel}` : (delayRemSec > 0 ? `Limit ${formatCountdownCompact(delayRemSec)}` : 'Limit'))
              : s.delayIsHourlyCap
                ? (delayRemSec > 0 ? `Cap ${formatCountdownCompact(delayRemSec)}` : 'Cap')
                : (delayRemSec > 0 ? `Wait ${formatCountdownCompact(delayRemSec)}` : 'Wait'))
            : s.status === 'waiting'
              ? 'Check'
              : s.status === 'sent'
                ? 'Sent'
                : s.status === 'done'
                  ? (s.statusReason === 'Task marked complete' || s.statusReason === 'All plan steps completed'
                    ? 'Done'
                    : s.statusReason === 'Waiting for your answer / choice' || String(s.statusReason || '').startsWith('MCP approval needed')
                      ? 'Ask'
                      : 'Idle')
                  : 'Watch';
    return {
      label: isSafe ? `Rebound · Safe (${count}/${maxLbl})` : `Rebound · Auto (${count}/${maxLbl})`,
      shortState,
      quickAction: 'STOP',
      tooltip: s.statusReason
        ? `${isSafe ? 'Safe mode (Native)' : 'Auto-Continue'} ON (${count}/${maxLbl}) — ${s.statusReason}`
        : `${isSafe ? 'Safe mode (Native)' : 'Auto-Continue'} ON (${count}/${maxLbl})`,
    };
  }

  // ---- Browser Runtime & Floating Shadow DOM Cockpit (per-tab, OFF by default) ----

  function mountAutoContinueUI(adapter) {
    const hasCdpBridge = typeof window.__reboundCdpSend === 'function';
    const docRoot = document.documentElement;
    const existingVer = docRoot && docRoot.dataset ? docRoot.dataset.reboundAcVersion : '';
    const existingOwner = docRoot && docRoot.dataset ? docRoot.dataset.reboundAcOwner : '';
    const existingHasCdp = docRoot && docRoot.dataset ? docRoot.dataset.reboundAcHasCdp === '1' : false;
    const hostConnected = Boolean(document.getElementById('rebound-autocontinue-host'));
    if (
      shouldYieldAutoContinueMount({
        hasCdpBridge,
        existingOwner,
        existingVer,
        existingHasCdp,
        hostConnected,
        sameWorldMounted: Boolean(window.__reboundAutoContinueMounted),
        sameWorldVersion: window.__reboundAutoContinueVersion || '',
        currentVersion: AUTOCONTINUE_VERSION,
      })
    ) {
      return;
    }
    const carryover = extractCarryoverAutoState(
      docRoot && docRoot.dataset ? docRoot.dataset.reboundAcState : '',
      typeof location !== 'undefined' ? location.href : ''
    );
    if (typeof window.__reboundAutoContinueUnmount === 'function') {
      try { window.__reboundAutoContinueUnmount(); } catch { /* ignore */ }
    }
    const instanceId = `ac_${Date.now()}_${Math.random().toString(16).slice(2, 8)}`;
    // Write dataset ownership BEFORE dispatching takeover so cross-world listeners
    // (where CustomEvent.detail becomes null across Chrome MAIN/ISOLATED worlds) unmount immediately.
    if (docRoot && docRoot.dataset) {
      docRoot.dataset.reboundAcOwner = instanceId;
      docRoot.dataset.reboundAcVersion = AUTOCONTINUE_VERSION;
      docRoot.dataset.reboundAcHasCdp = hasCdpBridge ? '1' : '0';
    }
    // Notify any instance running in another JS world (Extension ISOLATED vs CDP MAIN) to unmount cleanly.
    try {
      document.dispatchEvent(new CustomEvent('rebound-autocontinue-takeover', { detail: { instanceId, version: AUTOCONTINUE_VERSION } }));
    } catch { /* ignore */ }
    window.__reboundAutoContinueMounted = true;
    window.__reboundAutoContinueVersion = AUTOCONTINUE_VERSION;

    const state = {
      enabled: false, // Always starts OFF per tab
      autoAllow: DEFAULT_CONFIG.autoAllow,
      safeMode: (() => {
        try {
          const saved = localStorage.getItem(`rebound_ac_safe_mode_v1:${adapter.id}`);
          return saved === null ? Boolean(DEFAULT_CONFIG.safeMode) : saved === '1';
        } catch {
          return Boolean(DEFAULT_CONFIG.safeMode);
        }
      })(),
      shieldProfile: (() => {
        try {
          const saved = localStorage.getItem(`rebound_ac_shield_profile_v1:${adapter.id}`);
          return saved ? normalizeShieldProfile(saved) : 'balanced';
        } catch {
          return 'balanced';
        }
      })(),
      throttleTimestamps: (() => {
        try {
          const raw = localStorage.getItem(`rebound_ac_throttle_log_v1:${adapter.id}`);
          return pruneWindowLog(raw ? JSON.parse(raw) : [], 1800000, Date.now());
        } catch {
          return [];
        }
      })(),
      accountGuard: (() => {
        try {
          const raw = localStorage.getItem(`rebound_ac_guard_lock_v1:${adapter.id}`);
          const parsed = raw ? JSON.parse(raw) : null;
          const now = Date.now();
          if (parsed && Number(parsed.lockedUntilMs || 0) > now) {
            return {
              temperature: 'locked',
              locked: true,
              lockKind: String(parsed.lockKind || 'account_suspended'),
              lockReason: String(parsed.lockReason || 'Account locked'),
              lockedUntilMs: Number(parsed.lockedUntilMs || 0),
              lastRiskSnippet: String(parsed.lastRiskSnippet || ''),
              count10m: 0,
              cap10m: 0,
              count60m: 0,
              cap60m: 0,
              throttle30m: 0,
              lastActionMs: 0,
              syncedAt: 0,
            };
          }
        } catch { /* ignore */ }
        return {
          temperature: 'green',
          locked: false,
          lockKind: '',
          lockReason: '',
          lockedUntilMs: 0,
          lastRiskSnippet: '',
          count10m: 0,
          cap10m: 0,
          count60m: 0,
          cap60m: 0,
          throttle30m: 0,
          lastActionMs: 0,
          syncedAt: 0,
        };
      })(),
      jitterMaxSec: (() => {
        try {
          const saved = parseInt(localStorage.getItem(`rebound_ac_jitter_max_v1:${adapter.id}`) || '', 10);
          return Number.isFinite(saved) && saved >= 0 && saved <= 60 ? saved : DEFAULT_CONFIG.jitterMaxSec;
        } catch {
          return DEFAULT_CONFIG.jitterMaxSec;
        }
      })(),
      hourlyCap: (() => {
        try {
          const saved = parseInt(localStorage.getItem(`rebound_ac_hourly_cap_v1:${adapter.id}`) || '', 10);
          return Number.isFinite(saved) && saved >= 0 && saved <= 500 ? saved : DEFAULT_CONFIG.hourlyCap;
        } catch {
          return DEFAULT_CONFIG.hourlyCap;
        }
      })(),
      hourlyActionTimestamps: (() => {
        try {
          const raw = localStorage.getItem(`rebound_ac_hourly_log_v1:${adapter.id}`);
          return pruneHourlyActionLog(raw ? JSON.parse(raw) : [], Date.now());
        } catch {
          return [];
        }
      })(),
      safePending: null,
      autoClickContinue: (() => {
        try {
          const saved = localStorage.getItem(`rebound_ac_autoclick_continue_v1:${adapter.id}`);
          return saved === null ? Boolean(DEFAULT_CONFIG.autoClickContinue) : saved === '1';
        } catch {
          return Boolean(DEFAULT_CONFIG.autoClickContinue);
        }
      })(),
      continueClickCount: 0,
      autoAttach: DEFAULT_CONFIG.autoAttach,
      autoExtract: DEFAULT_CONFIG.autoExtract,
      continueMode: (() => {
        try {
          const saved = localStorage.getItem(`rebound_ac_continue_mode_v1:${adapter.id}`);
          return (saved === 'until_done' || saved === 'cues_only') ? saved : DEFAULT_CONFIG.continueMode;
        } catch {
          return DEFAULT_CONFIG.continueMode;
        }
      })(),
      promptPreset: DEFAULT_CONFIG.promptPreset,
      maxConsecutive: (() => {
        try {
          const saved = localStorage.getItem(`rebound_ac_max_turns_v1:${adapter.id}`);
          return saved !== null ? normalizeTurnCap(saved, DEFAULT_CONFIG.maxConsecutive) : DEFAULT_CONFIG.maxConsecutive;
        } catch {
          return DEFAULT_CONFIG.maxConsecutive;
        }
      })(),
      maxRetries: (() => {
        try {
          const saved = parseInt(localStorage.getItem(`rebound_ac_max_retries_v1:${adapter.id}`) || '', 10);
          return Number.isFinite(saved) && saved >= 0 && saved <= 10 ? saved : DEFAULT_CONFIG.maxRetries;
        } catch {
          return DEFAULT_CONFIG.maxRetries;
        }
      })(),
      maxAutoAllows: DEFAULT_CONFIG.maxAutoAllows,
      settleMs: DEFAULT_CONFIG.settleMs,
      allowSettleMs: DEFAULT_CONFIG.allowSettleMs,
      cooldownMs: DEFAULT_CONFIG.cooldownMs,
      allowCooldownMs: DEFAULT_CONFIG.allowCooldownMs,
      minDelaySec: (() => {
        try {
          const saved = parseInt(localStorage.getItem(`rebound_ac_min_delay_v1:${adapter.id}`) || '', 10);
          return Number.isFinite(saved) && saved >= 0 && saved <= 300 ? saved : DEFAULT_CONFIG.minDelaySec;
        } catch {
          return DEFAULT_CONFIG.minDelaySec;
        }
      })(),
      asyncWaitDefaultSec: DEFAULT_CONFIG.asyncWaitDefaultSec,
      maxAsyncWaitSec: DEFAULT_CONFIG.maxAsyncWaitSec,
      backoffEnabled: DEFAULT_CONFIG.backoffEnabled,
      autoWrapUpEnabled: DEFAULT_CONFIG.autoWrapUpEnabled,
      autoWrapUpPct: DEFAULT_CONFIG.autoWrapUpPct,
      autoSendIdleDraft: (() => {
        try {
          const saved = localStorage.getItem('rebound_ac_autosend_draft_v1');
          return saved === null ? DEFAULT_CONFIG.autoSendIdleDraft : saved !== '0';
        } catch {
          return DEFAULT_CONFIG.autoSendIdleDraft;
        }
      })(),
      idleDraftDelaySec: (() => {
        try {
          const saved = parseInt(localStorage.getItem('rebound_ac_idle_draft_delay_v1') || '', 10);
          return Number.isFinite(saved) && saved >= 3 && saved <= 120 ? saved : DEFAULT_CONFIG.idleDraftDelaySec;
        } catch {
          return DEFAULT_CONFIG.idleDraftDelaySec;
        }
      })(),
      confirmDestructive: (() => {
        try {
          const saved = localStorage.getItem('rebound_ac_confirm_destructive_v1');
          return saved === null ? DEFAULT_CONFIG.confirmDestructive !== false : saved !== '0';
        } catch {
          return DEFAULT_CONFIG.confirmDestructive !== false;
        }
      })(),
      pendingUiConfirm: null,
      sessionWrapUpSent: false,
      closingDue: '', // why a closing must be the next message (set when another model was taken for it)
      modelChange: null, // { from, to } while the closing is answered by another model
      freeModelSearchedUntil: 0, // one search per limit
      justEnabled: false,
      rateLimitJustCleared: false,
      customPrompt: '',
      consecutiveCount: 0,
      consecutiveRetries: 0,
      amnesiaRecoveryCount: 0,
      consecutiveSubmitFails: 0,
      allowCount: 0,
      asyncWaitStreak: 0,
      freqThrottleStreak: 0,
      adaptiveMinGapSec: 0,
      healthyTurnsSinceThrottle: 0,
      toolPollStreak: 0,
      lastToolCallSig: '',
      lastToolResultPayload: '',
      status: 'off', // off | watching | generating | allowing | cooldown | waiting | sent | stopped | paused_manual_stop | done
      statusReason: '',
      pausedByManualStop: false,
      delayUntil: 0,
      delayTotalSec: 0,
      delayReason: '',
      delayTurnKey: '',
      delayIsAsyncWait: false,
      delayIsRateLimit: false,
      delayIsFrequencyThrottle: false,
      delayIsHourlyCap: false,
      delayResetLabel: '',
      drawerOpen: false,
      harnessConfirmOpen: false,
      harnessDraft: '',
      inFlight: false,
      lastActionAt: 0,
      lastAllowAt: 0,
      sessionActivitySinceMs: Date.now(),
      lastComposerInputAt: 0,
      lastVoiceBtnClickAt: 0,
      lastObservedComposerText: null,
      lastComposerAttachAt: 0,
      lastUserSubmitAt: 0,
      lastUserSubmittedText: '',
      composerDraftArmed: false,
      queuedDraftSig: '',
      queuedDraftAt: 0,
      idleDraftSince: 0,
      idleDraftRemainingSec: 0,
      idleDraftPausedSig: '',
      manualMergeBypassSig: '',
      lastSubmittedPrompt: '',
      autoInjectedPrompts: [],
      dismissedDraftSig: '',
      lastDraftInfo: null,
      lastUrl: location.href,
      boundConversationUrl: location.href,
      projectScope: (() => {
        try { return sessionStorage.getItem('rebound_ac_scope_v1') || 'auto'; } catch { return 'auto'; }
      })(),
      mcpBusySince: 0,
      rawGroundTruth: null,
      groundTruth: null,
      geminiUsage: {
        status: 'idle',
        pct5h: null,
        pct7d: null,
        resetTime5h: null,
        resetTime7d: null,
        updatedAtMs: 0,
      },
      claudeUsageWarning: null,
      quotaAlertLoggedKey: '',
      toolBridgeMode: (() => {
        try {
          const saved = localStorage.getItem(`rebound_chat_mode_v1:${adapter.id}`);
          return (saved === 'full_auto' || saved === 'read_auto' || saved === 'manual' || saved === 'local_only') ? saved : 'full_auto';
        } catch {
          return 'full_auto';
        }
      })(), // 'full_auto' | 'read_auto' | 'manual' | 'local_only' (DeepSeek/Qwen <rebound_call> bridge)
      toolBridgeAllowWebWrites: (() => {
        try {
          const saved = localStorage.getItem(`rebound_chat_allow_web_writes_v1:${adapter.id}`);
          return saved === null ? Boolean(DEFAULT_CONFIG.toolBridgeAllowWebWrites) : saved === '1';
        } catch {
          return Boolean(DEFAULT_CONFIG.toolBridgeAllowWebWrites);
        }
      })(),
      toolBridgeProjects: [],
      toolBridgeToolsByProject: {},
      toolBridgeInstructionsByProject: {},
      toolBridgeSelectedIds: (() => {
        try {
          const raw = sessionStorage.getItem(`rebound_chat_sel_v1:${adapter.id}`);
          const parsed = raw ? JSON.parse(raw) : null;
          return Array.isArray(parsed) ? parsed : null;
        } catch {
          return null;
        }
      })(),
      toolBridgeResultBudgetChars: (() => {
        try {
          const saved = parseInt(localStorage.getItem(`rebound_chat_budget_v1:${adapter.id}`) || '', 10);
          return Number.isFinite(saved) && saved >= 8000 && saved <= 200000 ? saved : Number(adapter.defaultResultBudgetChars || 28000);
        } catch {
          return Number(adapter.defaultResultBudgetChars || 28000);
        }
      })(),
      toolBridgeAutoArm: (() => {
        try {
          const saved = localStorage.getItem(`rebound_chat_auto_arm_v1:${adapter.id}`);
          return saved === null ? true : saved !== '0';
        } catch {
          return true;
        }
      })(),
      toolBridgeSyncing: false,
      toolBridgeLastSyncAt: 0,
      toolBridgeLastSyncError: '',
      toolBridgeExtInvalidated: false,
      toolBridgeArmed: false,
      toolBridgeArmedProjects: [],
      toolBridgeArmedAtMs: 0,
      toolBridgeTurnCount: 0,
      toolBridgeContext: { pct: 0, estTokens: 0, windowTokens: Number(adapter.contextWindowTokens || 128000), level: 'ok', turnCount: 0 },
      toolBridgeFiles: [],
      toolBridgeFilesFetchedAt: 0,
      toolBridgeSystemPrompt: '',
      pendingToolCalls: null,
      advSettingsOpen: false,
      pillCollapsed: (() => {
        try { return localStorage.getItem('rebound_ac_pill_collapsed_v1') === '1'; } catch { return false; }
      })(),
      pillPos: (() => {
        try {
          const raw = localStorage.getItem(`rebound_ac_pill_pos_v1:${adapter.id}`);
          const p = raw ? JSON.parse(raw) : null;
          if (p && Number.isFinite(p.right) && Number.isFinite(p.bottom)) return p;
        } catch { /* ignore */ }
        return null;
      })(),
      profileKey: resolveProfileStorageKey({
        hostname: typeof location !== 'undefined' ? location.hostname : '',
        accountId: adapter && adapter.id === 'gemini' ? getGeminiAccountContext(typeof location !== 'undefined' ? location.pathname : '/').accountId : '',
      }),
      previousTexts: [],
      log: [],
    };

    let promptPresetExplicit = false;
    // Load default prompt style (general / dev) persisted per Chrome profile
    loadPromptPresetForProfile({
      hostname: typeof location !== 'undefined' ? location.hostname : '',
      accountId: adapter && adapter.id === 'gemini' ? getGeminiAccountContext(typeof location !== 'undefined' ? location.pathname : '/').accountId : '',
    }).then(res => {
      if (res && res.preset && !promptPresetExplicit) {
        state.promptPreset = normalizePromptPreset(res.preset);
        if (res.profileKey) state.profileKey = res.profileKey;
        render();
      }
    }).catch(() => {});

    // Live Gemini Web 5h/7d usage tracker (reimplemented natively, side-by-side compatible)
    let geminiUsagePollTimer = null;
    let geminiUsageAtToken = '';
    let geminiUsageFailCount = 0;
    let geminiUsageLastRefreshReq = 0;
    const geminiAcct = adapter && adapter.id === 'gemini'
      ? getGeminiAccountContext(typeof location !== 'undefined' ? location.pathname : '/')
      : null;

    function applyGeminiUsageSample(limits, sampleUpdatedAtMs) {
      if (!limits) return;
      const stampedMs = Number(sampleUpdatedAtMs);
      state.geminiUsage = {
        status: 'ok',
        pct5h: limits.pct5h != null ? limits.pct5h : (limits.ratio5h != null ? Math.round(limits.ratio5h * 100) : null),
        pct7d: limits.pct7d != null ? limits.pct7d : (limits.ratio7d != null ? Math.round(limits.ratio7d * 100) : null),
        resetTime5h: limits.resetTime5h || null,
        resetTime7d: limits.resetTime7d || null,
        updatedAtMs: Number.isFinite(stampedMs) && stampedMs > 0 ? stampedMs : Date.now(),
      };
      geminiUsageFailCount = 0;
      const pct5h = Number(state.geminiUsage.pct5h || 0);
      const threshold = Math.max(50, Math.min(99, Number(state.autoWrapUpPct || 90)));
      if (state.geminiUsage.pct5h != null && pct5h >= threshold) {
        const alertKey = `gemini5h:${state.geminiUsage.pct5h}`;
        if (state.quotaAlertLoggedKey !== alertKey) {
          state.quotaAlertLoggedKey = alertKey;
          addLog('info', `Gemini usage alert: 5h=${state.geminiUsage.pct5h}% · 7d=${state.geminiUsage.pct7d ?? '--'}% (>= ${threshold}% wrap-up threshold)`, false);
        }
      }
      render();
    }

    async function pollGeminiUsage(forceFetch) {
      if (!geminiAcct || typeof fetch !== 'function') return;
      if (!geminiUsageAtToken) {
        try {
          if (typeof window !== 'undefined' && window.WIZ_global_data && typeof window.WIZ_global_data.SNlM0e === 'string') {
            geminiUsageAtToken = window.WIZ_global_data.SNlM0e.trim();
          }
        } catch { /* ignore */ }
      }
      if (!geminiUsageAtToken) return;
      const chromeStorage = typeof chrome !== 'undefined' && chrome.storage && chrome.storage.local ? chrome.storage.local : null;
      const cacheTtlMs = state.enabled ? 6000 : 25000;
      if (!forceFetch && chromeStorage && typeof chromeStorage.get === 'function') {
        try {
          const cached = await new Promise(resolve => {
            const ret = chromeStorage.get([geminiAcct.dataKey, geminiAcct.fetchTimeKey], resolve);
            if (ret && typeof ret.then === 'function') ret.then(resolve, () => resolve({}));
          });
          if (cached && cached[geminiAcct.fetchTimeKey] && (Date.now() - Number(cached[geminiAcct.fetchTimeKey]) < cacheTtlMs) && cached[geminiAcct.dataKey]) {
            applyGeminiUsageSample(cached[geminiAcct.dataKey], cached[geminiAcct.fetchTimeKey]);
            return;
          }
        } catch { /* ignore */ }
      }
      if (!forceFetch && typeof localStorage !== 'undefined' && typeof localStorage.getItem === 'function') {
        try {
          const rawLs = localStorage.getItem(geminiAcct.dataKey);
          if (rawLs) {
            const parsedLs = JSON.parse(rawLs);
            if (parsedLs && parsedLs.limits && parsedLs.updatedAtMs && (Date.now() - Number(parsedLs.updatedAtMs) < cacheTtlMs)) {
              applyGeminiUsageSample(parsedLs.limits, parsedLs.updatedAtMs);
              return;
            }
          }
        } catch { /* ignore */ }
      }
      try {
        const res = await fetch(geminiAcct.apiUrl, {
          method: 'POST',
          credentials: 'include',
          headers: { 'Content-Type': 'application/x-www-form-urlencoded;charset=UTF-8' },
          body: new URLSearchParams({
            'f.req': '[[["jSf9Qc","[]",null,"generic"]]]',
            at: geminiUsageAtToken,
          }).toString(),
        });
        const text = await res.text();
        const limits = parseGeminiUsageResponse(text);
        if (limits) {
          applyGeminiUsageSample(limits);
          const nowStamp = Date.now();
          if (chromeStorage && typeof chromeStorage.set === 'function') {
            try {
              chromeStorage.set({
                [geminiAcct.dataKey]: limits,
                [geminiAcct.fetchTimeKey]: nowStamp,
              });
            } catch { /* ignore */ }
          }
          if (typeof localStorage !== 'undefined' && typeof localStorage.setItem === 'function') {
            try {
              localStorage.setItem(geminiAcct.dataKey, JSON.stringify({ limits, updatedAtMs: nowStamp }));
            } catch { /* ignore */ }
          }
          return;
        }
      } catch { /* handled below */ }
      geminiUsageFailCount += 1;
      if (Date.now() - geminiUsageLastRefreshReq > 60000) {
        geminiUsageLastRefreshReq = Date.now();
        try {
          window.postMessage({ __reboundGeminiUsageRefresh: 1 }, location.origin || '*');
        } catch { /* ignore */ }
      }
      if (geminiUsageFailCount >= 3) {
        state.geminiUsage.status = 'error';
        render();
      }
    }

    const onGeminiUsageMessage = ev => {
      if (!geminiAcct || ev.source !== window) return;
      if (location.origin && ev.origin && ev.origin !== location.origin) return;
      if (!ev.data || ev.data.__reboundGeminiUsageToken !== 1 || !ev.data.token) return;
      const isFirst = !geminiUsageAtToken;
      geminiUsageAtToken = String(ev.data.token).trim();
      if (isFirst && geminiUsageAtToken) {
        pollGeminiUsage(false).catch(() => {});
        if (!geminiUsagePollTimer) {
          geminiUsagePollTimer = setInterval(() => { pollGeminiUsage(false).catch(() => {}); }, 30000);
        }
      }
    };

    const onChromeStorageChanged = (changes, area) => {
      if (area !== 'local' || !changes) return;
      if (changes[PROMPT_PRESET_STORAGE_KEY] && typeof changes[PROMPT_PRESET_STORAGE_KEY].newValue === 'string') {
        const nextPreset = normalizePromptPreset(changes[PROMPT_PRESET_STORAGE_KEY].newValue);
        if (nextPreset !== state.promptPreset) {
          state.promptPreset = nextPreset;
          render();
        }
      }
      if (geminiAcct && changes[geminiAcct.dataKey] && changes[geminiAcct.dataKey].newValue) {
        applyGeminiUsageSample(changes[geminiAcct.dataKey].newValue);
      }
    };

    const onWindowStorage = ev => {
      if (!geminiAcct || !ev || ev.key !== geminiAcct.dataKey || !ev.newValue) return;
      try {
        const parsed = JSON.parse(ev.newValue);
        if (parsed && parsed.limits) {
          applyGeminiUsageSample(parsed.limits);
        }
      } catch { /* ignore */ }
    };

    if (geminiAcct) {
      window.addEventListener('message', onGeminiUsageMessage);
      window.addEventListener('storage', onWindowStorage);
      try {
        window.postMessage({ __reboundGeminiUsageRefresh: 1 }, location.origin || '*');
      } catch { /* ignore */ }
      // Hydrate from recent cache if available
      if (typeof chrome !== 'undefined' && chrome.storage && chrome.storage.local && typeof chrome.storage.local.get === 'function') {
        try {
          const ret = chrome.storage.local.get([geminiAcct.dataKey, geminiAcct.fetchTimeKey], cached => {
            if (cached && cached[geminiAcct.dataKey] && cached[geminiAcct.fetchTimeKey] && (Date.now() - Number(cached[geminiAcct.fetchTimeKey]) < 120000)) {
              applyGeminiUsageSample(cached[geminiAcct.dataKey]);
            }
          });
          if (ret && typeof ret.then === 'function') {
            ret.then(cached => {
              if (cached && cached[geminiAcct.dataKey] && cached[geminiAcct.fetchTimeKey] && (Date.now() - Number(cached[geminiAcct.fetchTimeKey]) < 120000)) {
                applyGeminiUsageSample(cached[geminiAcct.dataKey]);
              }
            }).catch(() => {});
          }
        } catch { /* ignore */ }
      }
      // If running in CDP MAIN world, WIZ_global_data may already be accessible directly.
      pollGeminiUsage(false).catch(() => {});
      if (!geminiUsagePollTimer) {
        geminiUsagePollTimer = setInterval(() => { pollGeminiUsage(false).catch(() => {}); }, 30000);
      }
    }
    if (typeof chrome !== 'undefined' && chrome.storage && chrome.storage.onChanged && typeof chrome.storage.onChanged.addListener === 'function') {
      chrome.storage.onChanged.addListener(onChromeStorageChanged);
    }

    function getLiveUsageQuotaSnapshot(doc) {
      if (adapter && typeof adapter.detectUsageWarning === 'function') {
        const warn = adapter.detectUsageWarning(doc || document);
        state.claudeUsageWarning = warn || null;
        if (warn && warn.matched) {
          const threshold = Math.max(50, Math.min(99, Number(state.autoWrapUpPct || 90)));
          if (warn.pct >= threshold) {
            const alertKey = `claude:${warn.pct}:${warn.rawText.slice(0, 40)}`;
            if (state.quotaAlertLoggedKey !== alertKey) {
              state.quotaAlertLoggedKey = alertKey;
              addLog('info', `Claude.ai usage alert (${warn.pct}%): ${warn.rawText}`, false);
            }
          }
          return {
            pct: warn.pct,
            source: 'claude_banner',
            detail: warn.rawText,
          };
        }
      }
      if (adapter && adapter.id === 'gemini' && state.geminiUsage) {
        const p5 = state.geminiUsage.pct5h;
        const p7 = state.geminiUsage.pct7d;
        // Only the rolling 5h session quota triggers wrap-up; 7d weekly quota is informational only.
        if (p5 != null) {
          const n5 = Number(p5 || 0);
          return {
            pct: n5,
            source: 'gemini_5h',
            detail: `5h=${n5}% (7d=${p7 ?? '--'}%)`,
            resetTime5h: state.geminiUsage.resetTime5h || null,
          };
        }
      }
      return null;
    }

    function isUsageNearLimit() {
      const quota = getLiveUsageQuotaSnapshot(document);
      return Boolean(quota && Number(quota.pct || 0) >= Math.max(50, Math.min(99, Number(state.autoWrapUpPct || 90))));
    }

    function setProjectScope(nextScope) {
      state.projectScope = String(nextScope || 'auto').trim() || 'auto';
      try { sessionStorage.setItem('rebound_ac_scope_v1', state.projectScope); } catch { /* ignore */ }
      if (state.rawGroundTruth) {
        const turns = adapter.findModelTurns(document);
        const lastTurn = turns.length ? turns[turns.length - 1] : null;
        state.groundTruth = resolveScopedGroundTruth(state.rawGroundTruth, {
          projectScope: state.projectScope,
          chatTitle: typeof adapter.detectConversationTitle === 'function' ? adapter.detectConversationTitle(document) : '',
          connectorHints: typeof adapter.detectConnectorHints === 'function' ? adapter.detectConnectorHints(document) : '',
          lastTurnText: lastTurn ? adapter.extractTurnText(lastTurn) : '',
        });
      }
      render();
    }

    async function fetchGroundTruth(lastTurnText) {
      if (!hasBridgeTransport()) return null;
      try {
        const resp = await sendToolBridgeMsg({ type: 'GET_AUTOCONTINUE_GROUND_TRUTH' });
        if (resp && resp.ok && resp.groundTruth && typeof resp.groundTruth === 'object') {
          state.rawGroundTruth = resp.groundTruth;
          const scoped = resolveScopedGroundTruth(resp.groundTruth, {
            projectScope: state.projectScope,
            chatTitle: typeof adapter.detectConversationTitle === 'function' ? adapter.detectConversationTitle(document) : '',
            connectorHints: typeof adapter.detectConnectorHints === 'function' ? adapter.detectConnectorHints(document) : '',
            lastTurnText: typeof lastTurnText === 'string' ? lastTurnText : '',
          });
          state.groundTruth = scoped;
          return scoped;
        }
      } catch {
        // ignore bridge errors; fall back to DOM + protocol tags
      }
      return null;
    }

    const seenTurnKeys = new Set();
    const seenToolTurnKeys = new Set();
    // What was produced for a turn but not accepted by the chat yet: only the send is ever retried.
    let pendingToolReply = null;
    let pendingAttachSend = null;
    // Every stop bumps the epoch, so work started before it knows it may no longer act.
    let actionEpoch = 0;
    let scopeSinceMs = Date.now();
    let blankPageHadTurns = false;
    const notifiedAskTurnKeys = new Set();
    const clickedContinueButtons = new WeakMap();
    const makeTurnKey = createTurnKeyResolver();
    const CA = (typeof window !== 'undefined' && window.ReboundChatAgent) ? window.ReboundChatAgent : null;

    let highlightedSafeBtn = null;
    let safeHighlightTimer = null;

    function ensureSafeHighlightStyle() {
      if (typeof document === 'undefined' || !document.head || typeof document.createElement !== 'function') return;
      if (document.getElementById('rebound-safe-highlight-style')) return;
      try {
        const st = document.createElement('style');
        st.id = 'rebound-safe-highlight-style';
        st.textContent = `
          @keyframes reboundSafePulse {
            0%, 100% { box-shadow: 0 0 0 3px rgba(245, 158, 11, 0.92), 0 0 18px rgba(245, 158, 11, 0.55) !important; }
            50% { box-shadow: 0 0 0 5px rgba(251, 191, 36, 0.55), 0 0 24px rgba(245, 158, 11, 0.85) !important; }
          }
          [data-rebound-safe-target="1"] {
            outline: 2px solid #f59e0b !important;
            outline-offset: 2px !important;
            border-radius: 8px !important;
            animation: reboundSafePulse 1.35s ease-in-out infinite !important;
            position: relative !important;
            z-index: 2147482000 !important;
          }
        `;
        document.head.appendChild(st);
      } catch { /* ignore */ }
    }

    function clearSafeHighlight() {
      if (safeHighlightTimer) {
        clearTimeout(safeHighlightTimer);
        safeHighlightTimer = null;
      }
      if (highlightedSafeBtn) {
        try {
          if (typeof highlightedSafeBtn.removeAttribute === 'function') {
            highlightedSafeBtn.removeAttribute('data-rebound-safe-target');
          }
        } catch { /* ignore */ }
        highlightedSafeBtn = null;
      }
      if (typeof document !== 'undefined' && typeof document.querySelectorAll === 'function') {
        try {
          for (const el of document.querySelectorAll('[data-rebound-safe-target="1"]')) {
            el.removeAttribute('data-rebound-safe-target');
          }
        } catch { /* ignore */ }
      }
    }

    function highlightSafeButton(btn) {
      clearSafeHighlight();
      if (!btn || !btn.isConnected) return false;
      ensureSafeHighlightStyle();
      try {
        if (typeof btn.setAttribute === 'function') {
          btn.setAttribute('data-rebound-safe-target', '1');
        }
        if (typeof btn.scrollIntoView === 'function') {
          btn.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
        }
        highlightedSafeBtn = btn;
        return true;
      } catch {
        return false;
      }
    }

    function clearSafePending(opts) {
      const o = opts || {};
      if (o.markSeen && state.safePending && state.safePending.turnKey) {
        seenTurnKeys.add(state.safePending.turnKey);
      }
      state.safePending = null;
      clearSafeHighlight();
    }

    function getShieldProfileKey() {
      const host = typeof location !== 'undefined' ? String(location.hostname || adapter.id) : adapter.id;
      return resolveProfileStorageKey({ hostname: host });
    }

    function persistLocalGuardLock() {
      try {
        if (state.accountGuard && state.accountGuard.locked && Number(state.accountGuard.lockedUntilMs || 0) > Date.now()) {
          localStorage.setItem(`rebound_ac_guard_lock_v1:${adapter.id}`, JSON.stringify({
            lockKind: state.accountGuard.lockKind || 'account_suspended',
            lockReason: state.accountGuard.lockReason || 'Account locked',
            lockedUntilMs: Number(state.accountGuard.lockedUntilMs || 0),
            lastRiskSnippet: state.accountGuard.lastRiskSnippet || '',
          }));
        } else {
          localStorage.removeItem(`rebound_ac_guard_lock_v1:${adapter.id}`);
        }
      } catch { /* ignore */ }
    }

    function computeLocalAccountGuard(nowMs) {
      const now = Number.isFinite(Number(nowMs)) ? Number(nowMs) : Date.now();
      const cur = state.accountGuard || {};
      const lockUntil = Number(cur.lockedUntilMs || 0) > now ? Number(cur.lockedUntilMs) : 0;
      const ev = evaluateAccountShieldBudget(
        state.hourlyActionTimestamps,
        state.throttleTimestamps,
        adapter.id,
        state.shieldProfile,
        now,
        { lockedUntilMs: lockUntil, lockReason: cur.lockReason }
      );
      state.hourlyActionTimestamps = ev.actions60;
      state.throttleTimestamps = ev.throttles30;
      const mergedCount10 = Math.max(ev.count10m, Number(cur.syncedAt && now - cur.syncedAt < 90000 ? cur.count10m : 0) || 0);
      const mergedCount60 = Math.max(ev.count60m, Number(cur.syncedAt && now - cur.syncedAt < 90000 ? cur.count60m : 0) || 0);
      const mergedThrottles = Math.max(ev.throttle30m, Number(cur.syncedAt && now - cur.syncedAt < 90000 ? cur.throttle30m : 0) || 0);
      const mergedTemp = ev.locked
        ? 'locked'
        : (mergedThrottles >= 2 || (ev.cap10m > 0 && mergedCount10 >= ev.cap10m) || (ev.cap60m > 0 && mergedCount60 >= ev.cap60m))
          ? 'red'
          : (mergedThrottles === 1 || (ev.cap10m > 0 && mergedCount10 * 4 >= ev.cap10m * 3) || (ev.cap60m > 0 && mergedCount60 * 5 >= ev.cap60m * 4))
            ? 'orange'
            : ((ev.cap10m > 0 && mergedCount10 * 2 >= ev.cap10m) || (ev.cap60m > 0 && mergedCount60 * 2 >= ev.cap60m))
              ? 'yellow'
              : 'green';
      state.accountGuard = Object.assign({}, cur, {
        temperature: mergedTemp,
        locked: ev.locked,
        lockKind: ev.locked ? (cur.lockKind || 'account_suspended') : '',
        lockReason: ev.locked ? (cur.lockReason || 'Account locked') : '',
        lockedUntilMs: ev.lockedUntilMs,
        count10m: mergedCount10,
        cap10m: ev.cap10m,
        count60m: mergedCount60,
        cap60m: ev.cap60m,
        throttle30m: mergedThrottles,
        escalateSafeMode: mergedThrottles >= 2 && ev.policy.preset !== 'free',
        lastActionMs: Math.max(Number(cur.lastActionMs || 0), ev.actions60.length ? ev.actions60[ev.actions60.length - 1] : 0),
      });
      return Object.assign({}, ev, {
        temperature: mergedTemp,
        count10m: mergedCount10,
        count60m: mergedCount60,
        throttle30m: mergedThrottles,
        escalateSafeMode: state.accountGuard.escalateSafeMode,
      });
    }

    function applyRemoteAccountGuard(resp) {
      if (!resp || !resp.ok) return null;
      const now = Date.now();
      const locked = Boolean(resp.locked && Number(resp.lockedUntilMs || 0) > now);
      state.accountGuard = {
        temperature: String(resp.temperature || (locked ? 'locked' : 'green')),
        locked,
        lockKind: locked ? String(resp.lockKind || 'account_suspended') : '',
        lockReason: locked ? String(resp.lockReason || 'Account locked') : '',
        lockedUntilMs: locked ? Number(resp.lockedUntilMs || 0) : 0,
        lastRiskSnippet: String(resp.lastRiskSnippet || (state.accountGuard && state.accountGuard.lastRiskSnippet) || ''),
        count10m: Number(resp.count10m || 0),
        cap10m: Number(resp.cap10m || 0),
        count60m: Number(resp.count60m || 0),
        cap60m: Number(resp.cap60m || 0),
        throttle30m: Number(resp.throttle30m || 0),
        lastActionMs: Number(resp.lastActionMs || 0),
        escalateSafeMode: Boolean(resp.escalateSafeMode),
        syncedAt: now,
      };
      persistLocalGuardLock();
      return resp;
    }

    async function syncAccountGuardFromBridge(force) {
      const now = Date.now();
      if (!force && state.accountGuard && state.accountGuard.syncedAt && now - state.accountGuard.syncedAt < 6000) {
        return computeLocalAccountGuard(now);
      }
      if (!hasBridgeTransport()) {
        return computeLocalAccountGuard(now);
      }
      try {
        const resp = await sendToolBridgeMsg({
          type: 'ACCOUNT_GUARD_CHECK',
          surface: adapter.id,
          profileKey: getShieldProfileKey(),
          shieldProfile: state.shieldProfile,
        });
        if (resp && resp.ok) {
          applyRemoteAccountGuard(resp);
          return resp;
        }
      } catch { /* ignore */ }
      return computeLocalAccountGuard(now);
    }

    function reportAccountGuardRisk(kind, reason, lockedUntilMs, snippet) {
      const now = Date.now();
      const rk = String(kind || 'frequency_throttle');
      if (rk === 'frequency_throttle') {
        state.throttleTimestamps = pruneWindowLog((state.throttleTimestamps || []).concat([now]), 1800000, now);
        try { localStorage.setItem(`rebound_ac_throttle_log_v1:${adapter.id}`, JSON.stringify(state.throttleTimestamps)); } catch { /* ignore */ }
      } else {
        const until = Number(lockedUntilMs || 0) > now ? Number(lockedUntilMs) : (now + 24 * 3600 * 1000);
        state.accountGuard = Object.assign({}, state.accountGuard || {}, {
          temperature: 'locked',
          locked: true,
          lockKind: rk,
          lockReason: String(reason || rk),
          lockedUntilMs: Math.max(Number((state.accountGuard && state.accountGuard.lockedUntilMs) || 0), until),
          lastRiskSnippet: String(snippet || '').slice(0, 200),
          syncedAt: now,
        });
        persistLocalGuardLock();
      }
      const localEval = computeLocalAccountGuard(now);
      if (hasBridgeTransport()) {
        sendToolBridgeMsg({
          type: 'ACCOUNT_GUARD_REPORT_RISK',
          surface: adapter.id,
          profileKey: getShieldProfileKey(),
          shieldProfile: state.shieldProfile,
          kind: rk,
          reason: String(reason || ''),
          lockedUntilMs: Number(lockedUntilMs || 0),
          snippet: String(snippet || '').slice(0, 200),
        }).then(resp => {
          if (resp && resp.ok) {
            applyRemoteAccountGuard(resp);
            render();
          }
        }).catch(() => {});
      }
      return localEval;
    }

    function unlockAccountGuardManual() {
      state.throttleTimestamps = [];
      state.freqThrottleStreak = 0;
      state.adaptiveMinGapSec = 0;
      state.healthyTurnsSinceThrottle = 0;
      state.accountGuard = Object.assign({}, state.accountGuard || {}, {
        temperature: 'green',
        locked: false,
        lockKind: '',
        lockReason: '',
        lockedUntilMs: 0,
        throttle30m: 0,
        escalateSafeMode: false,
        syncedAt: Date.now(),
      });
      try {
        localStorage.removeItem(`rebound_ac_throttle_log_v1:${adapter.id}`);
      } catch { /* ignore */ }
      persistLocalGuardLock();
      if (hasBridgeTransport()) {
        sendToolBridgeMsg({
          type: 'ACCOUNT_GUARD_UNLOCK',
          surface: adapter.id,
          profileKey: getShieldProfileKey(),
          shieldProfile: state.shieldProfile,
        }).then(resp => {
          if (resp && resp.ok) {
            applyRemoteAccountGuard(resp);
            render();
          }
        }).catch(() => {});
      }
      addLog('info', 'Account Shield manually unlocked by user', true);
      render();
    }

    function handleCriticalAccountRisk(risk, keyHint) {
      if (!risk || !risk.critical) return false;
      const rk = String(risk.kind || 'account_suspended');
      const reason = String(risk.reason || rk);
      const untilMs = Number(risk.lockedUntilMs || 0);
      const snippet = String(risk.rawText || risk.reason || '');
      reportAccountGuardRisk(rk, reason, untilMs, snippet);
      const stopMsg = rk === 'account_suspended'
        ? `CRITICAL Account Shield stop: ${reason}`
        : rk === 'captcha_challenge'
          ? 'Account Shield paused: human verification / CAPTCHA detected'
          : `Account Shield paused: ${reason}`;
      if (state.enabled) {
        stopNow(stopMsg, true);
      } else {
        state.status = 'stopped';
        state.statusReason = stopMsg;
        addLog('error', stopMsg, false);
        render();
      }
      state.drawerOpen = true;
      notifyAgentAskIfNeeded(rk, `risk:${rk}:${keyHint || fnv1aHex(snippet)}`, snippet || stopMsg);
      render();
      return true;
    }

    function recordHourlyAction() {
      const now = Date.now();
      state.hourlyActionTimestamps = pruneHourlyActionLog(
        (Array.isArray(state.hourlyActionTimestamps) ? state.hourlyActionTimestamps : []).concat([now]),
        now
      );
      try {
        localStorage.setItem(`rebound_ac_hourly_log_v1:${adapter.id}`, JSON.stringify(state.hourlyActionTimestamps));
      } catch { /* ignore */ }
      computeLocalAccountGuard(now);
      if (hasBridgeTransport()) {
        sendToolBridgeMsg({
          type: 'ACCOUNT_GUARD_RECORD',
          surface: adapter.id,
          profileKey: getShieldProfileKey(),
          shieldProfile: state.shieldProfile,
        }).then(resp => {
          if (resp && resp.ok) {
            applyRemoteAccountGuard(resp);
            render();
          }
        }).catch(() => {});
      }
    }

    function gateAndArmHourlyCap(turnKey) {
      const now = Date.now();
      const shield = computeLocalAccountGuard(now);
      if (shield.locked) {
        stopNow(`Account Shield locked: ${state.accountGuard.lockReason || 'account safety lock'}`, true);
        return false;
      }
      const check = checkHourlyCap(state.hourlyActionTimestamps, state.hourlyCap, now);
      state.hourlyActionTimestamps = check.timestamps;
      const blockedByUserCap = !check.allowed;
      const blockedByShield = !shield.allowed && shield.waitSeconds > 0;
      if (!blockedByUserCap && !blockedByShield) return true;
      const waitSec = Math.max(blockedByUserCap ? check.waitSeconds : 0, blockedByShield ? shield.waitSeconds : 0);
      const capReason = blockedByUserCap
        ? `hourly cap ${check.count}/${check.cap}/h`
        : shield.reason;
      clearDelayState();
      state.delayTotalSec = waitSec;
      state.delayUntil = now + waitSec * 1000;
      state.delayReason = capReason;
      state.delayTurnKey = String(turnKey || '');
      state.delayIsAsyncWait = false;
      state.delayIsRateLimit = false;
      state.delayIsHourlyCap = true;
      state.status = 'cooldown';
      state.statusReason = blockedByUserCap
        ? `Hourly cap reached (${check.count}/${check.cap}/h) · waiting ${formatCountdownCompact(waitSec)}`
        : `Account Shield pacing (${capReason}) · waiting ${formatCountdownCompact(waitSec)}`;
      addLog('wait', state.statusReason, true);
      delayTimer = setTimeout(() => {
        delayTimer = null;
        if (!state.enabled || state.inFlight) return;
        evaluatePage().catch(() => {});
      }, Math.min(waitSec * 1000 + 80, 2147483000));
      render();
      return false;
    }

    function tryStandaloneAutoClickContinue() {
      if (!state.autoClickContinue || state.enabled || state.inFlight) return false;
      if (typeof adapter.findContinueButton !== 'function') return false;
      if (adapter.isGenerating(document)) return false;
      const btn = adapter.findContinueButton(document);
      if (!btn) return false;
      if (state.safeMode) {
        const sKey = `safe:standalone_continue:${fnv1aHex(cleanButtonLabel(btn) || 'Continue')}`;
        if (!highlightedSafeBtn || highlightedSafeBtn !== btn) {
          highlightSafeButton(btn);
          state.safePending = {
            kind: 'highlight_button',
            buttonKind: 'continue',
            action: 'click_continue',
            turnKey: sKey,
            reason: 'safe_pause_continue',
            prompt: '',
            buttonLabel: cleanButtonLabel(btn) || 'Continue',
            createdAt: Date.now(),
          };
          state.status = 'safe_pending';
          state.statusReason = `Safe mode: click "${state.safePending.buttonLabel}"`;
          addLog('ask', state.statusReason, true);
          notifyAgentAskIfNeeded('safe_continue', sKey, `Safe mode paused: click "${state.safePending.buttonLabel}" to continue.`);
          render();
        }
        return false;
      }
      const capCheck = checkHourlyCap(state.hourlyActionTimestamps, state.hourlyCap, Date.now());
      if (!capCheck.allowed) return false;
      const lastClicked = Number(clickedContinueButtons.get(btn) || 0);
      if (lastClicked && Date.now() - lastClicked < 4000) return false;
      clickedContinueButtons.set(btn, Date.now());
      state.continueClickCount = Number(state.continueClickCount || 0) + 1;
      state.lastActionAt = Date.now();
      recordHourlyAction();
      try { btn.click(); } catch { return false; }
      addLog('continue', `Auto-clicked Continue button (#${state.continueClickCount})`, true);
      render();
      return true;
    }
    const chatFileCache = CA && typeof CA.createFileReadCache === 'function' ? CA.createFileReadCache() : null;
    const chatPrefetchCache = CA && typeof CA.createSpeculativePrefetchCache === 'function' ? CA.createSpeculativePrefetchCache() : null;
    const chatCallStatuses = new Map();
    let chatDomEnhanceTimer = null;
    let lastSpeculativePrefetchAt = 0;
    let lastThoughtDriftKey = '';
    let lastThoughtDriftAt = 0;

    function hasBridgeTransport() {
      if (typeof window !== 'undefined' && typeof window.__reboundCdpSend === 'function') return true;
      return Boolean(typeof chrome !== 'undefined' && chrome.runtime && typeof chrome.runtime.sendMessage === 'function');
    }

    function isExtInvalidatedError(errStr) {
      return /extension context invalidated|could not establish connection|receiving end does not exist/i.test(String(errStr || ''));
    }

    function formatShortClock(tsMs) {
      const n = Number(tsMs || 0);
      if (!n) return '';
      try {
        const d = new Date(n);
        const hh = String(d.getHours()).padStart(2, '0');
        const mm = String(d.getMinutes()).padStart(2, '0');
        return `${hh}:${mm}`;
      } catch {
        return '';
      }
    }

    async function sendToolBridgeMsg(msg) {
      if (typeof window !== 'undefined' && typeof window.__reboundCdpSend === 'function') {
        state.toolBridgeExtInvalidated = false;
        return window.__reboundCdpSend(msg);
      }
      if (typeof chrome !== 'undefined' && chrome.runtime && typeof chrome.runtime.sendMessage === 'function') {
        return new Promise(resolve => {
          try {
            chrome.runtime.sendMessage(msg, resp => {
              const lastErr = (chrome.runtime && chrome.runtime.lastError && chrome.runtime.lastError.message) || '';
              if (lastErr) {
                if (isExtInvalidatedError(lastErr)) {
                  state.toolBridgeExtInvalidated = true;
                }
                resolve({ ok: false, error: lastErr, extInvalidated: isExtInvalidatedError(lastErr) });
                return;
              }
              if (!resp) {
                resolve({ ok: false, error: 'Empty extension reply' });
                return;
              }
              state.toolBridgeExtInvalidated = false;
              resolve(resp);
            });
          } catch (err) {
            const errStr = String(err && err.message ? err.message : err);
            const invalidated = isExtInvalidatedError(errStr);
            if (invalidated) {
              state.toolBridgeExtInvalidated = true;
            }
            resolve({ ok: false, error: errStr, extInvalidated: invalidated });
          }
        });
      }
      return { ok: false, error: 'No rebound-mcp transport available' };
    }

    function reconcileThreadArmedState() {
      if (!adapter.supportsToolBridge || !CA || typeof CA.detectThreadArmedState !== 'function') {
        return { armed: Boolean(state.toolBridgeArmed), projects: state.toolBridgeArmedProjects || [], source: 'state', userTurns: 0, modelTurns: 0 };
      }
      const dom = CA.detectThreadArmedState(document, adapter);
      if (dom.armed) {
        state.toolBridgeArmed = true;
        if (dom.projects.length) state.toolBridgeArmedProjects = dom.projects;
        return dom;
      }
      // Keep fresh optimistic flag briefly while React mounts the just-submitted 1st turn bubble.
      const optimisticFresh = Boolean(
        state.toolBridgeArmed &&
        state.toolBridgeArmedAtMs &&
        (Date.now() - state.toolBridgeArmedAtMs < 8000) &&
        dom.userTurns === 0
      );
      if (!optimisticFresh) {
        state.toolBridgeArmed = false;
        state.toolBridgeArmedProjects = [];
      }
      return optimisticFresh
        ? { armed: true, projects: state.toolBridgeArmedProjects || [], source: 'optimistic', userTurns: dom.userTurns, modelTurns: dom.modelTurns }
        : dom;
    }

    function getBridgeReadiness() {
      const domArmed = reconcileThreadArmedState();
      const connProjs = (state.toolBridgeProjects || []).filter(p => p && p.enabled !== false && p.connected);
      const selProjs = getSelectedToolBridgeProjects();
      const info = {
        hasCdp: Boolean(typeof window !== 'undefined' && typeof window.__reboundCdpSend === 'function'),
        hasExtension: Boolean(typeof chrome !== 'undefined' && chrome.runtime && typeof chrome.runtime.sendMessage === 'function'),
        extInvalidated: Boolean(state.toolBridgeExtInvalidated),
        syncing: Boolean(state.toolBridgeSyncing),
        lastSyncAt: Number(state.toolBridgeLastSyncAt || 0),
        lastSyncError: String(state.toolBridgeLastSyncError || ''),
        connectedCount: connProjs.length,
        selectedCount: selProjs.length,
        totalConfigured: Array.isArray(state.toolBridgeProjects) ? state.toolBridgeProjects.length : 0,
        threadArmed: Boolean(domArmed.armed),
        armedProjects: domArmed.projects || [],
        autoArm: Boolean(state.toolBridgeAutoArm),
        isBlankChat: domArmed.userTurns === 0 && domArmed.modelTurns === 0,
      };
      if (CA && typeof CA.resolveBridgeReadiness === 'function') {
        return CA.resolveBridgeReadiness(info);
      }
      return {
        extension: { level: info.extInvalidated ? 'err' : 'ok', label: info.extInvalidated ? 'Reload tab' : (info.hasCdp ? 'CDP live' : 'Ext OK'), detail: '' },
        projects: { level: connProjs.length ? 'ok' : 'warn', label: connProjs.length ? `${selProjs.length}/${connProjs.length}` : 'No project', detail: '' },
        thread: { level: info.threadArmed ? 'ok' : 'idle', label: info.threadArmed ? 'Armed' : 'Unarmed', detail: '' },
        overall: info.extInvalidated ? 'err' : (info.threadArmed ? 'ok' : 'idle'),
        pillChip: info.extInvalidated ? 'Reload' : (info.threadArmed ? 'Armed' : ''),
      };
    }

    function shouldInterceptFirstMessageArm(submittedTxt) {
      if (!adapter.supportsToolBridge || !state.toolBridgeAutoArm || !CA) return false;
      const clean = String(submittedTxt || '').trim();
      if (!clean || clean.startsWith('/') || clean.includes('<!-- REBOUND_MCP_START -->') || clean.includes('<rebound_results')) {
        return false;
      }
      if (Array.isArray(state.toolBridgeSelectedIds) && state.toolBridgeSelectedIds.length === 0) {
        return false;
      }
      const domArmed = reconcileThreadArmedState();
      if (domArmed.armed || domArmed.userTurns > 0 || domArmed.modelTurns > 0) return false;
      if (getSelectedToolBridgeProjects().length > 0) return true;
      // Intercept even before initial GET_STATE completes so fast 1st messages never slip out unarmed.
      return !state.toolBridgeLastSyncAt && !state.toolBridgeExtInvalidated && hasBridgeTransport();
    }

    function getSelectedToolBridgeProjects() {
      const connected = (state.toolBridgeProjects || []).filter(p => p && p.enabled !== false && p.connected);
      if (!Array.isArray(state.toolBridgeSelectedIds)) return connected;
      const sel = new Set(state.toolBridgeSelectedIds);
      return connected.filter(p => sel.has(p.id));
    }

    function saveSelectedToolBridgeIds() {
      try {
        const key = `rebound_chat_sel_v1:${adapter.id}`;
        if (!Array.isArray(state.toolBridgeSelectedIds)) {
          sessionStorage.removeItem(key);
        } else {
          sessionStorage.setItem(key, JSON.stringify(state.toolBridgeSelectedIds));
        }
      } catch { /* ignore */ }
    }

    function buildActiveCompactPreamble() {
      const selected = getSelectedToolBridgeProjects();
      if (!selected.length) return '';
      if (CA && typeof CA.buildCompactPreamble === 'function') {
        return CA.buildCompactPreamble({
          projects: selected,
          toolsByProject: state.toolBridgeToolsByProject,
          instructionsByProject: state.toolBridgeInstructionsByProject,
          mode: state.toolBridgeMode || 'full_auto',
        });
      }
      return state.toolBridgeSystemPrompt || '';
    }

    function approvePendingToolCalls(pInfo, opts) {
      if (!pInfo || state.inFlight) return;
      if (pInfo.url && !isSameConversationUrl(pInfo.url, location.href)) {
        state.pendingToolCalls = null;
        addLog('stop', 'Tool call not run: it belongs to another conversation', false);
        render();
        return;
      }
      const localOnly = Boolean((opts && opts.localOnly) || pInfo.effectiveMode === 'local_only');
      state.inFlight = true;
      runToolBridgeCalls(pInfo.calls, pInfo.turnKey, pInfo.lastTurn, pInfo.rawText, pInfo.webToolsActive, true, Boolean(pInfo.fromThought), localOnly)
        .catch(() => {})
        .finally(() => {
          state.inFlight = false;
          render();
        });
    }

    function applyPendingToolCallsLocally(pInfo) {
      return approvePendingToolCalls(pInfo, { localOnly: true });
    }

    function rejectPendingToolCalls(pInfo) {
      if (!pInfo) return;
      seenToolTurnKeys.add(pInfo.turnKey);
      chatCallStatuses.set(pInfo.turnKey, {
        status: 'error',
        calls: pInfo.calls,
        fromThought: Boolean(pInfo.fromThought),
        results: pInfo.calls.map(c => ({ ok: false, tool: c.tool, ms: 0 })),
      });
      state.pendingToolCalls = null;
      addLog('stop', 'Rejected pending tool call(s)', false);
      runChatDomEnhancement();
      render();
    }

    function runChatDomEnhancement() {
      if (!adapter.supportsToolBridge || !CA) return;
      try {
        if (typeof CA.enhanceChatDom === 'function') {
          CA.enhanceChatDom(document, adapter, {
            callStatuses: chatCallStatuses,
            pendingToolCalls: state.pendingToolCalls,
            onApprove: approvePendingToolCalls,
            onApplyLocal: applyPendingToolCallsLocally,
            onReject: rejectPendingToolCalls,
            confirmDestructive: state.confirmDestructive !== false,
            getTurnKey: makeTurnKey,
          });
        }
        if (typeof CA.estimateConversationContext === 'function') {
          state.toolBridgeContext = CA.estimateConversationContext(adapter, document, {
            contextWindowTokens: adapter.contextWindowTokens || 128000,
          });
        }
        reconcileThreadArmedState();
      } catch { /* ignore */ }
    }

    function scheduleChatDomEnhancement() {
      if (!adapter.supportsToolBridge || !CA) return;
      if (chatDomEnhanceTimer) return;
      chatDomEnhanceTimer = setTimeout(() => {
        chatDomEnhanceTimer = null;
        runChatDomEnhancement();
      }, 220);
    }

    async function fetchToolBridgeProjectFiles(force) {
      if (!adapter.supportsToolBridge) return [];
      const now = Date.now();
      if (!force && state.toolBridgeFiles.length && now - state.toolBridgeFilesFetchedAt < 45000) {
        return state.toolBridgeFiles;
      }
      const selected = getSelectedToolBridgeProjects();
      const projName = selected[0] ? selected[0].name : '';
      try {
        const resp = await sendToolBridgeMsg({ type: 'LIST_PROJECT_FILES', project: projName, limit: 400 });
        if (resp && resp.ok && Array.isArray(resp.files)) {
          state.toolBridgeFiles = resp.files;
          state.toolBridgeFilesFetchedAt = Date.now();
          return resp.files;
        }
      } catch { /* ignore */ }
      return state.toolBridgeFiles;
    }

    async function runChatHandoff() {
      if (!adapter.supportsToolBridge || !CA) return false;
      const selected = getSelectedToolBridgeProjects();
      const primary = selected[0] ? selected[0].name : '';
      addLog('info', 'Compiling /handoff snapshot...', true);
      const snap = await sendToolBridgeMsg({ type: 'GET_HANDOFF_SNAPSHOT', project: primary }).catch(() => ({ ok: false }));
      const compactPreamble = buildActiveCompactPreamble();
      const chatTitle = typeof adapter.detectConversationTitle === 'function' ? adapter.detectConversationTitle(document) : '';
      let thoughtMemory = '';
      if (typeof CA.extractThoughtMemoryForHandoff === 'function') {
        const turnsH = adapter.findModelTurns(document);
        const lastTurnH = turnsH.length ? turnsH[turnsH.length - 1] : null;
        const latestThought = (lastTurnH && typeof adapter.extractThoughtText === 'function' ? adapter.extractThoughtText(lastTurnH, document) : '')
          || (typeof adapter.extractActiveThoughtText === 'function' ? adapter.extractActiveThoughtText(document) : '');
        if (latestThought) {
          thoughtMemory = CA.extractThoughtMemoryForHandoff(latestThought);
        }
      }
      const handoffPrompt = CA.buildHandoffPrompt({
        projects: selected,
        snapshot: snap && snap.ok ? snap : {},
        recentLog: state.log,
        chatTitle,
        contextPct: state.toolBridgeContext ? state.toolBridgeContext.pct : 0,
        compactPreamble,
        thoughtMemory,
      });
      const targetUrl = adapter.newChatUrl || `${location.origin}/`;
      CA.savePendingHandoff(location.origin, {
        prompt: handoffPrompt,
        autoSubmit: true,
        projectIds: selected.map(p => p.id),
        toolBridgeMode: state.toolBridgeMode,
      });
      const openResp = await sendToolBridgeMsg({
        type: 'OPEN_HANDOFF_TAB',
        url: targetUrl,
        prompt: handoffPrompt,
        autoSubmit: true,
        injectInstructions: false,
      }).catch(() => ({ ok: false }));
      if (!(openResp && openResp.ok)) {
        try { window.open(targetUrl, '_blank', 'noopener'); } catch { /* ignore */ }
      }
      addLog('info', 'Opened fresh /handoff chat tab', true);
      return true;
    }

    function setComposerValueNative(composer, text) {
      if (!composer) return;
      if (composer.tagName === 'TEXTAREA' || composer.tagName === 'INPUT') {
        let applied = false;
        try {
          const proto = composer.tagName === 'TEXTAREA'
            ? (typeof HTMLTextAreaElement !== 'undefined' && HTMLTextAreaElement.prototype)
            : (typeof HTMLInputElement !== 'undefined' && HTMLInputElement.prototype);
          const desc = proto ? Object.getOwnPropertyDescriptor(proto, 'value') : null;
          if (desc && typeof desc.set === 'function') {
            desc.set.call(composer, text);
            applied = true;
          }
        } catch { /* fallback */ }
        if (!applied) composer.value = text;
        composer.dispatchEvent(new Event('input', { bubbles: true }));
        composer.dispatchEvent(new Event('change', { bubbles: true }));
      } else {
        composer.textContent = text;
        composer.dispatchEvent(new Event('input', { bubbles: true }));
      }
    }

    async function runOneShotContextPack(composer, extraRaw) {
      if (!adapter.supportsToolBridge || !CA || typeof CA.buildOneShotPackPrompt !== 'function') return false;
      const comp = composer || adapter.findComposer(document);
      if (!comp) {
        addLog('stop', '/pack failed: composer not found', false);
        return false;
      }
      if (!state.toolBridgeProjects.length && !state.toolBridgeExtInvalidated) {
        await refreshToolBridgeState(false);
      }
      const selected = getSelectedToolBridgeProjects();
      const primary = selected[0] ? selected[0].name : '';
      const rawInput = String(extraRaw != null ? extraRaw : getEditableText(comp)).trim();
      const paths = [];
      const seenP = new Set();
      const atRe = /@([a-zA-Z0-9_./-]+\.[a-zA-Z0-9]{1,10})/g;
      let am;
      while ((am = atRe.exec(rawInput)) !== null) {
        const p = am[1];
        if (p && !seenP.has(p.toLowerCase())) {
          seenP.add(p.toLowerCase());
          paths.push(p);
        }
      }
      const cleanedTokens = [];
      for (const tok of rawInput.split(/\s+/).filter(Boolean)) {
        if (/^@?[a-zA-Z0-9_./-]+\/[a-zA-Z0-9_./-]+\.[a-zA-Z0-9]{1,10}$/.test(tok) && paths.length < 8) {
          const p = tok.replace(/^@+/, '');
          if (!seenP.has(p.toLowerCase())) {
            seenP.add(p.toLowerCase());
            paths.push(p);
            continue;
          }
        }
        cleanedTokens.push(tok);
      }
      const userTask = cleanedTokens.join(' ').trim();
      addLog('info', `Packing 1-shot DeepThink context${paths.length ? ` (${paths.length} file(s))` : ''}...`, true);
      const pack = await sendToolBridgeMsg({
        type: 'BUILD_ONESHOT_PACK',
        project: primary,
        paths,
      }).catch(() => ({ ok: false }));
      if (!(pack && pack.ok)) {
        addLog('stop', `Pack 1-Shot failed: ${(pack && pack.error) || 'no connected project'}`, false);
        return false;
      }
      state.toolBridgeMode = 'local_only';
      try { localStorage.setItem(`rebound_chat_mode_v1:${adapter.id}`, 'local_only'); } catch { /* ignore */ }
      const prompt = CA.buildOneShotPackPrompt({
        project: pack.project || primary,
        folder: pack.folder || '',
        userTask,
        plan: pack.plan || '',
        gitStatus: pack.gitStatus || '',
        gitDiffStat: pack.gitDiffStat || '',
        files: pack.files || [],
      });
      setComposerValueNative(comp, prompt);
      state.statusReason = '1-Shot pack ready — click Send manually (0 auto-replies)';
      addLog('info', `Prepared 1-Shot DeepThink pack (${(pack.files || []).length} file(s), Local 1-Shot mode ON) — click Send`, true);
      render();
      return true;
    }

    async function handleChatSlashCommand(composer, rawText) {
      if (!adapter.supportsToolBridge || !CA) return false;
      const trimmed = String(rawText || '').trim();
      const cmdMatch = trimmed.match(/^\/(pack|handoff|plan|diff|git|tools)\b(.*)$/i);
      if (!cmdMatch) return false;
      const cmd = cmdMatch[1].toLowerCase();
      const extra = (cmdMatch[2] || '').trim();
      if (cmd === 'pack') {
        await runOneShotContextPack(composer, extra);
        return true;
      }
      if (cmd === 'handoff') {
        setComposerValueNative(composer, '');
        await runChatHandoff();
        return true;
      }
      if (cmd === 'tools') {
        setComposerValueNative(composer, '');
        state.drawerOpen = true;
        render();
        addLog('info', 'Opened Tool Bridge panel (/tools)', true);
        return true;
      }
      const selected = getSelectedToolBridgeProjects();
      const primary = selected[0] ? selected[0].name : '';
      const snap = await sendToolBridgeMsg({ type: 'GET_HANDOFF_SNAPSHOT', project: primary }).catch(() => ({ ok: false }));
      if (!(snap && snap.ok)) {
        addLog('stop', `/${cmd} failed: no connected project`, false);
        return true;
      }
      let body = '';
      if (cmd === 'plan') {
        body = snap.plan ? `[Project plan: ${snap.project}]\n${snap.plan}` : `[Project plan: ${snap.project}] No active plan.`;
      } else if (cmd === 'git') {
        body = snap.gitStatus ? `[git status: ${snap.project}]\n\`\`\`\n${snap.gitStatus}\n\`\`\`` : `[git status: ${snap.project}] Clean working tree.`;
      } else if (cmd === 'diff') {
        body = snap.gitDiffStat ? `[git diff --stat: ${snap.project}]\n\`\`\`\n${snap.gitDiffStat}\n\`\`\`` : `[git diff --stat: ${snap.project}] No uncommitted diff.`;
      }
      const outText = extra ? `${body}\n\n${extra}` : body;
      setComposerValueNative(composer, outText);
      addLog('info', `Expanded /${cmd} into composer`, true);
      return true;
    }

    async function maybeAutoArmFirstMessage(composer, rawText) {
      if (!adapter.supportsToolBridge || !state.toolBridgeAutoArm || !CA) return false;
      const clean = String(rawText || '').trim();
      if (!clean || clean.includes('<!-- REBOUND_MCP_START -->') || clean.includes('<rebound_results')) return false;
      const domArmed = reconcileThreadArmedState();
      if (domArmed.armed || domArmed.userTurns > 0 || domArmed.modelTurns > 0) return false;
      const startKey = getChatConversationKey(location.href);
      state.inFlight = true;
      try {
        if ((!state.toolBridgeProjects.length || !state.toolBridgeLastSyncAt) && !state.toolBridgeExtInvalidated) {
          await refreshToolBridgeState(false);
        }
        if (getChatConversationKey(location.href) !== startKey) {
          addLog('stop', 'Message not sent: the conversation changed', false);
          return true;
        }
        const selected = getSelectedToolBridgeProjects();
        const preamble = buildActiveCompactPreamble();
        if (!preamble || !selected.length || state.toolBridgeExtInvalidated) {
          const fallbackRes = await adapter.submitPrompt(document, clean, {
            allowNonEmpty: true,
            allowAttachments: true,
            lastSubmittedPrompt: state.lastSubmittedPrompt,
            autoInjectedPrompts: state.autoInjectedPrompts,
          });
          if (fallbackRes && (fallbackRes === true || fallbackRes.ok)) {
            state.lastUserSubmitAt = Date.now();
            state.lastUserSubmittedText = clean;
            const reason = state.toolBridgeExtInvalidated
              ? 'Sent unarmed (extension reloaded — refresh tab)'
              : 'Sent unarmed (no connected project)';
            addLog('stop', reason, false);
          }
          return true;
        }
        const wrapped = CA.wrapFirstUserMessage(clean, preamble, { skipSlash: true });
        if (!wrapped.armed) return false;
        if (!state.enabled) {
          setEnabled(true);
        }
        recordAutoInjectedPrompt(wrapped.text);
        const res = await adapter.submitPrompt(document, wrapped.text, {
          allowNonEmpty: true,
          allowAttachments: true,
          lastSubmittedPrompt: state.lastSubmittedPrompt,
          autoInjectedPrompts: state.autoInjectedPrompts,
        });
        if (res && (res === true || res.ok)) {
          state.toolBridgeArmed = true;
          state.toolBridgeArmedProjects = selected.map(p => p.name).filter(Boolean);
          state.toolBridgeArmedAtMs = Date.now();
          state.lastSubmittedPrompt = wrapped.text;
          state.lastUserSubmitAt = Date.now();
          state.lastUserSubmittedText = clean;
          state.status = 'awaiting_response';
          state.statusReason = `Armed (${state.toolBridgeArmedProjects.join(', ')})`;
          addLog('info', `Auto-armed 1st message (${state.toolBridgeArmedProjects.join(', ')})`, true);
          setTimeout(() => { runChatDomEnhancement(); render(); }, 600);
          return true;
        }
        const failMsg = (res && res.reason) || 'Could not submit armed message';
        addLog('stop', `Auto-arm failed: ${failMsg}`, false);
      } finally {
        state.inFlight = false;
        render();
      }
      return false;
    }

    async function refreshToolBridgeState(manual) {
      if (!adapter.supportsToolBridge || typeof window === 'undefined' || !window.ReboundProtocol) return null;
      if (state.toolBridgeSyncing) return null;
      state.toolBridgeSyncing = true;
      if (manual) state.toolBridgeLastSyncError = '';
      render();
      try {
        const resp = await sendToolBridgeMsg({ type: 'GET_STATE', autoConnect: true });
        state.toolBridgeLastSyncAt = Date.now();
        if (resp && resp.ok && resp.state) {
          state.toolBridgeProjects = Array.isArray(resp.state.projects) ? resp.state.projects : [];
          state.toolBridgeToolsByProject = (resp.state.toolsByProject && typeof resp.state.toolsByProject === 'object') ? resp.state.toolsByProject : {};
          state.toolBridgeInstructionsByProject = (resp.state.instructionsByProject && typeof resp.state.instructionsByProject === 'object') ? resp.state.instructionsByProject : {};
          state.toolBridgeSystemPrompt = String(resp.state.systemPrompt || '');
          state.toolBridgeLastSyncError = '';
          state.toolBridgeExtInvalidated = false;
          const srvMode = resp.state.settings && resp.state.settings.mode;
          let hasLocalMode = false;
          try { hasLocalMode = Boolean(localStorage.getItem(`rebound_chat_mode_v1:${adapter.id}`)); } catch { /* ignore */ }
          if (!hasLocalMode && (srvMode === 'full_auto' || srvMode === 'read_auto' || srvMode === 'manual' || srvMode === 'local_only')) {
            state.toolBridgeMode = srvMode;
          }
          if (hasLocalMode || state.toolBridgeAllowWebWrites) {
            sendToolBridgeMsg({
              type: 'SET_SETTINGS',
              patch: { mode: state.toolBridgeMode, allowWebWrites: Boolean(state.toolBridgeAllowWebWrites) },
              persist: false,
            }).catch(() => {});
          }
          reconcileThreadArmedState();
          if (manual) {
            const connCount = state.toolBridgeProjects.filter(p => p && p.enabled !== false && p.connected).length;
            addLog('info', `Synced: ${connCount} project(s) connected`, connCount > 0);
          }
          return resp.state;
        }
        const errMsg = (resp && resp.error) || 'Bridge unavailable';
        state.toolBridgeLastSyncError = errMsg;
        if (manual) {
          addLog('stop', state.toolBridgeExtInvalidated ? 'Extension reloaded — press F5' : `Sync failed: ${errMsg}`, false);
        }
      } catch (err) {
        const errMsg = String(err && err.message ? err.message : err);
        state.toolBridgeLastSyncError = errMsg;
        if (isExtInvalidatedError(errMsg)) state.toolBridgeExtInvalidated = true;
        if (manual) addLog('stop', `Sync failed: ${errMsg}`, false);
      } finally {
        state.toolBridgeSyncing = false;
        render();
      }
      return null;
    }

    function maybeSpeculativePrefetchFromThought(activeThoughtText) {
      if (!adapter.supportsToolBridge || !CA || !chatPrefetchCache || !state.toolBridgeArmed) return;
      if (state.safeMode || state.toolBridgeMode === 'manual') return;
      const P = typeof window !== 'undefined' ? window.ReboundProtocol : null;
      if (!P || typeof CA.extractSpeculativeReadCalls !== 'function') return;
      if (!activeThoughtText || !activeThoughtText.includes('<rebound_call') || !activeThoughtText.includes('</rebound_call>')) return;
      const now = Date.now();
      if (now - lastSpeculativePrefetchAt < 1200) return;
      const selectedProjs = getSelectedToolBridgeProjects();
      if (!selectedProjs.some(p => p && p.connected !== false)) return;
      const candidates = CA.extractSpeculativeReadCalls(activeThoughtText, P, { maxCalls: 2 })
        .filter(c => !chatPrefetchCache.hasOrPending(c, now));
      if (!candidates.length) return;
      lastSpeculativePrefetchAt = now;
      const budgetChars = Number(state.toolBridgeResultBudgetChars || adapter.defaultResultBudgetChars || 28000);
      for (const c of candidates) {
        chatPrefetchCache.markPending(c, now);
        sendToolBridgeMsg({
          type: 'EXECUTE_CALLS',
          calls: [c],
          turnId: `prefetch:${now}:${c.hash || ''}`,
          webToolsActive: false,
          allowWebWrites: false,
          modeOverride: 'read_auto',
          userApproved: false,
          maxTotalChars: budgetChars,
        }).then(resp => {
          const r0 = resp && Array.isArray(resp.results) ? resp.results[0] : null;
          if (r0 && r0.ok) {
            chatPrefetchCache.store(c, r0, (resp && resp.images) || []);
          } else {
            chatPrefetchCache.clearPending(c);
          }
        }).catch(() => {
          chatPrefetchCache.clearPending(c);
        });
      }
    }

    async function maybeInterruptThoughtDrift(activeThoughtText, liveProbe) {
      if (!state.enabled || state.inFlight || state.safeMode) return false;
      // Account Shield: never interrupt streaming & force extra sends when account health is yellow/orange/red/locked.
      const shieldNow = computeLocalAccountGuard(Date.now());
      if (shieldNow.locked || (state.shieldProfile !== 'free' && shieldNow.temperature !== 'green')) return false;
      if (!adapter.supportsToolBridge || !CA || typeof CA.detectThoughtDrift !== 'function' || !state.toolBridgeArmed) return false;
      if (!activeThoughtText || activeThoughtText.length < 60) return false;
      const selectedProjs = getSelectedToolBridgeProjects();
      const connectedProjs = selectedProjs.filter(p => p && p.connected !== false);
      if (!connectedProjs.length) return false;
      const drift = CA.detectThoughtDrift(activeThoughtText, {
        threadArmed: true,
        connectedProjects: connectedProjs.length,
        primaryProject: connectedProjs[0] ? connectedProjs[0].name : '',
      });
      if (!drift || !drift.drifted || !drift.correctionPrompt) return false;
      const driftKey = `${(liveProbe && liveProbe.userSig) || 'u'}:${drift.kind}`;
      if (driftKey === lastThoughtDriftKey || (Date.now() - lastThoughtDriftAt < 20000)) return false;
      const stopBtn = typeof adapter.findStopButton === 'function' ? adapter.findStopButton(document) : null;
      if (!stopBtn) return false;
      if (inspectLiveDraft(false).hasDraft) return false;

      lastThoughtDriftKey = driftKey;
      lastThoughtDriftAt = Date.now();
      const flight = takeFlight();
      state.inFlight = true;
      try {
        try { stopBtn.click(); } catch { /* ignore */ }
        addLog('retry', `Thought drift (${drift.kind}) — stopped & redirecting`, true);
        state.status = 'waiting';
        state.statusReason = `Redirecting from ${drift.kind}...`;
        render();
        const deadline = Date.now() + 2200;
        while (Date.now() < deadline && adapter.isGenerating(document)) {
          await bgSleep(220);
        }
        if (!canStillAct(flight) || inspectLiveDraft(false).hasDraft) return true;
        recordAutoInjectedPrompt(drift.correctionPrompt);
        const sendRes = await adapter.submitPrompt(document, drift.correctionPrompt, {
          allowNonEmpty: true,
          allowStaleOnly: true,
          lastSubmittedPrompt: state.lastSubmittedPrompt,
          autoInjectedPrompts: state.autoInjectedPrompts,
        });
        if (sendRes && (sendRes === true || sendRes.ok)) {
          state.lastSubmittedPrompt = drift.correctionPrompt;
          state.lastActionAt = Date.now();
          recordHourlyAction();
          state.status = 'awaiting_response';
          state.statusReason = 'Redirected from thought drift...';
        }
        return true;
      } finally {
        state.inFlight = false;
        render();
      }
    }

    /** Identity of a turn that does not depend on DOM nodes: its text, the message it answers, and its rank among identical pairs. */
    function toolTurnSignature(turnEl, cleanText) {
      const users = typeof adapter.findUserTurns === 'function' ? adapter.findUserTurns(document) : [];
      const answeredHash = el => {
        const before = users.filter(u => typeof u.compareDocumentPosition === 'function' && (u.compareDocumentPosition(el) & 4));
        const last = before[before.length - 1];
        const raw = last ? ((last.dataset && last.dataset.reboundRawText) || last.textContent || '') : '';
        return fnv1aHex(raw.replace(/\s+/g, ' ').trim());
      };
      const pairOf = (el, text) => `${fnv1aHex(text)}-${el ? answeredHash(el) : 'none'}`;
      const own = pairOf(turnEl, cleanText);
      let rank = 0;
      for (const t of adapter.findModelTurns(document)) {
        if (t === turnEl) break;
        if (pairOf(t, adapter.extractTurnText(t)) === own) rank += 1;
      }
      return `${own}-${rank}`;
    }

    // The server replays the stored result of a key it already ran: same chat and same turn must give the same key
    // after a reload, another chat never.
    function conversationScope() {
      return isBlankChatUrl(location.href) ? instanceId : getChatConversationKey(location.href);
    }

    function toolTurnId(signature) {
      return `${fnv1aHex(conversationScope())}-${signature}`;
    }

    function holdToolReply(flight) {
      const kept = isSameConversationUrl(flight.url, location.href);
      if (!kept) pendingToolReply = null;
      addLog('stop', `Tool result not sent: ${whyCancelled(flight)}${kept ? ' (kept, sent if you turn Auto back on here)' : ''}`, false);
      render();
      return false;
    }

    function retryToolReplyLater(reply, delayMs) {
      setTimeout(() => {
        if (state.inFlight || pendingToolReply !== reply) return;
        if (state.enabled) {
          evaluatePage().catch(() => {});
        } else if (reply.manual) {
          // Approved by hand with Auto OFF: no loop would come back to it.
          state.inFlight = true;
          submitToolReply(reply, takeFlight()).catch(() => {}).finally(() => { state.inFlight = false; render(); });
        }
      }, delayMs);
    }

    async function runToolBridgeCalls(calls, turnKey, lastTurn, rawText, webToolsActive, userApproved, fromThought, localOnly) {
      const P = window.ReboundProtocol;
      if (!P) return false;
      const isFromThought = Boolean(fromThought || calls.some(c => c && c.fromThought));
      const isLocalOnly = Boolean(localOnly || state.toolBridgeMode === 'local_only');
      const flight = takeFlight();
      const signature = toolTurnSignature(lastTurn, lastTurn ? adapter.extractTurnText(lastTurn) : rawText);
      // From here the tools count as run: whatever happens to the answer, they never run again for this turn.
      seenToolTurnKeys.add(turnKey);
      state.pendingToolCalls = null;
      state.status = 'allowing';
      state.statusReason = isFromThought
        ? `Running ${calls.length} recovered thought call(s)...`
        : `Running ${calls.length} MCP tool call(s)...`;
      state.toolBridgeTurnCount += 1;
      const turnNum = state.toolBridgeTurnCount;
      chatCallStatuses.set(turnKey, { status: 'running', calls, fromThought: isFromThought, results: [], ms: 0 });
      runChatDomEnhancement();
      render();

      const t0 = Date.now();
      const selectedProjs = getSelectedToolBridgeProjects();
      const remoteCalls = [];
      const remoteIndices = [];
      const mergedResults = new Array(calls.length);
      let images = [];
      let hadParseError = false;
      let prefetchHits = 0;

      calls.forEach((c, idx) => {
        if (!c || !c.valid) hadParseError = true;
        if (c && c.valid && c.tool === 'rebound_help' && CA && typeof CA.handleReboundHelpCall === 'function') {
          mergedResults[idx] = CA.handleReboundHelpCall(c, {
            projects: selectedProjs.length ? selectedProjs : state.toolBridgeProjects,
            toolsByProject: state.toolBridgeToolsByProject,
          });
        } else {
          if (chatFileCache && c && c.valid) {
            chatFileCache.invalidateForWrite(c);
          }
          if (chatPrefetchCache && c && c.valid) {
            chatPrefetchCache.invalidateForWrite(c);
            const hit = chatPrefetchCache.consume(c);
            if (hit && hit.result) {
              prefetchHits += 1;
              const processedHit = chatFileCache ? chatFileCache.processResult(c, hit.result, turnNum) : hit.result;
              mergedResults[idx] = processedHit;
              if (Array.isArray(hit.images) && hit.images.length) {
                images = images.concat(hit.images);
              }
              return;
            }
          }
          remoteCalls.push(c);
          remoteIndices.push(idx);
        }
      });

      let formatted = '';
      const budgetChars = Number(state.toolBridgeResultBudgetChars || adapter.defaultResultBudgetChars || 28000);
      let needReformat = remoteCalls.length !== calls.length;

      if (remoteCalls.length > 0) {
        const resp = await sendToolBridgeMsg({
          type: 'EXECUTE_CALLS',
          calls: remoteCalls,
          turnId: toolTurnId(signature),
          conversationId: conversationScope(),
          webToolsActive: Boolean(webToolsActive),
          allowWebWrites: Boolean(state.toolBridgeAllowWebWrites),
          modeOverride: state.toolBridgeMode || 'full_auto',
          userApproved: Boolean(userApproved),
          maxTotalChars: budgetChars,
        }).catch(err => ({ ok: false, error: String((err && err.message) || err) }));
        const remRes = (resp && Array.isArray(resp.results)) ? resp.results : [];
        if (resp && Array.isArray(resp.images) && resp.images.length) {
          images = images.concat(resp.images);
        }
        for (let i = 0; i < remoteIndices.length; i++) {
          const origIdx = remoteIndices[i];
          const rObj = remRes[i] || { ok: false, tool: remoteCalls[i].tool || 'error', error: (resp && resp.error) || 'Tool call failed', text: '', ms: 0 };
          const processed = chatFileCache ? chatFileCache.processResult(remoteCalls[i], rObj, turnNum) : rObj;
          if (processed && processed.cachedDelta) needReformat = true;
          mergedResults[origIdx] = processed;
        }
        if (!needReformat && resp && resp.formatted) {
          formatted = String(resp.formatted);
        }
      }

      if (!formatted) {
        formatted = P.formatToolResults(mergedResults, { maxTotalChars: budgetChars });
      }

      if (CA && typeof CA.buildAntiDriftReminder === 'function') {
        const reminder = CA.buildAntiDriftReminder({
          turnNum,
          hadParseError,
          contextPct: state.toolBridgeContext ? state.toolBridgeContext.pct : 0,
          primaryProject: selectedProjs[0] ? selectedProjs[0].name : '',
        });
        if (reminder) {
          formatted = `${formatted}\n${reminder}`;
        }
      }

      const elapsedMs = Date.now() - t0;
      const anyErr = mergedResults.some(r => r && !r.ok);
      chatCallStatuses.set(turnKey, { status: anyErr ? 'error' : 'ok', calls, fromThought: isFromThought, appliedLocally: isLocalOnly, results: mergedResults, ms: elapsedMs });
      runChatDomEnhancement();

      // Local 1-Shot mode: execute tools locally on disk and STOP with ZERO chat reply sent back.
      if (isLocalOnly) {
        seenTurnKeys.add(turnKey);
        lastProcessedEl = lastTurn;
        lastProcessedRaw = lastTurn ? (lastTurn.textContent || '') : rawText;
        const cleanActedLocal = lastTurn ? adapter.extractTurnText(lastTurn) : '';
        markTurnActed(lastTurn, adapter.findModelTurns(document).length, cleanActedLocal);
        const srcNoteLoc = isFromThought ? ' [thought]' : '';
        state.status = 'done';
        state.statusReason = `Applied ${calls.length} tool(s) locally (0 chat reply, ${elapsedMs}ms)`;
        addLog('continue', `Applied ${calls.length} <rebound_call> locally${srcNoteLoc} (0 reply sent, ${elapsedMs}ms)`, !anyErr);
        render();
        return !anyErr;
      }

      pendingToolReply = {
        turnKey, signature, calls, lastTurn, rawText, cleanText: lastTurn ? adapter.extractTurnText(lastTurn) : rawText, formatted, mergedResults, images, attachedImgs: 0,
        isFromThought, elapsedMs, prefetchHits, anyErr, paced: false, manual: !state.enabled,
      };
      return submitToolReply(pendingToolReply, flight);
    }

    async function submitToolReply(reply, flight) {
      const { turnKey, calls, lastTurn, rawText, formatted, mergedResults, isFromThought, elapsedMs, prefetchHits, anyErr } = reply;
      if (!canStillAct(flight)) return holdToolReply(flight);

      // Auto-attach images returned by MCP tools (especially useful on Qwen multimodal)
      if (reply.images.length > 0 && CA && typeof CA.attachMediaFilesToComposer === 'function') {
        const images = reply.images;
        reply.images = [];
        const attRes = await CA.attachMediaFilesToComposer(document, adapter, images);
        if (attRes && attRes.ok) {
          reply.attachedImgs = attRes.count || images.length;
          await bgSleep(350);
          addLog('attach', `Auto-attached ${reply.attachedImgs} tool image(s)`, true);
        }
      }

      // Sync shared account budget before submitting <rebound_results>
      await syncAccountGuardFromBridge(false);
      if (state.accountGuard && state.accountGuard.locked) {
        stopNow(`Account Shield locked: ${state.accountGuard.lockReason || 'account safety lock'}`, true);
        return false;
      }
      if (!canStillAct(flight)) return holdToolReply(flight);

      // Anti-flood pacing + Account Shield + hourly cap before submitting <rebound_results>
      const currentToolCallSig = calls.map(c => `${c && c.project || ''}:${c && c.tool || ''}:${JSON.stringify(c && c.arguments || {})}`).join('|');
      const pacing = reply.paced ? { waitSeconds: 0, nextPollStreak: state.toolPollStreak } : computeToolBridgePacingSec(calls, {
        mergedResults,
        adapterId: adapter.id,
        shieldProfile: state.shieldProfile,
        payloadChars: formatted.length,
        lastActionAt: state.lastActionAt,
        sharedLastActionAt: state.accountGuard ? state.accountGuard.lastActionMs : 0,
        nowMs: Date.now(),
        minDelaySec: state.minDelaySec,
        adaptiveMinGapSec: state.adaptiveMinGapSec,
        jitterMaxSec: state.jitterMaxSec,
        toolPollStreak: state.toolPollStreak,
        lastToolCallSig: state.lastToolCallSig,
        currentToolCallSig,
      });
      state.toolPollStreak = pacing.nextPollStreak;
      state.lastToolCallSig = currentToolCallSig;
      if (pacing.waitSeconds > 0 && state.enabled) {
        const paceEnd = Date.now() + pacing.waitSeconds * 1000;
        state.delayTotalSec = pacing.waitSeconds;
        state.delayUntil = paceEnd;
        state.delayReason = pacing.reason || `antiflood_gap (${pacing.waitSeconds}s)`;
        state.delayTurnKey = turnKey;
        state.delayIsAsyncWait = Boolean(pacing.isActivePolling);
        state.delayIsRateLimit = false;
        state.delayIsFrequencyThrottle = false;
        state.delayIsHourlyCap = false;
        state.status = 'cooldown';
        state.statusReason = `Waiting ${pacing.waitSeconds}s / ${pacing.waitSeconds}s (${state.delayReason})`;
        addLog('wait', `Anti-flood pacing: waiting ${pacing.waitSeconds}s before sending tool result (${state.delayReason})`, true);
        render();
        while (Date.now() < paceEnd) {
          if (!canStillAct(flight)) {
            clearDelayState();
            return holdToolReply(flight);
          }
          const remSec = Math.max(1, Math.ceil((paceEnd - Date.now()) / 1000));
          state.status = 'cooldown';
          state.statusReason = `Waiting ${remSec}s / ${pacing.waitSeconds}s (${state.delayReason})`;
          render();
          await bgSleep(Math.min(600, Math.max(80, paceEnd - Date.now())));
        }
        clearDelayState();
        if (!canStillAct(flight)) return holdToolReply(flight);
      }
      reply.paced = true;

      if (!gateAndArmHourlyCap(turnKey)) {
        if (reply.manual) retryToolReplyLater(reply, Math.max(1000, state.delayUntil - Date.now() + 200));
        return false;
      }

      seenTurnKeys.add(turnKey);
      lastProcessedEl = lastTurn;
      lastProcessedRaw = lastTurn ? (lastTurn.textContent || '') : rawText;
      state.lastToolResultPayload = formatted;
      recordAutoInjectedPrompt(formatted);
      const sendRes = await adapter.submitPrompt(document, formatted, {
        allowNonEmpty: true,
        allowStaleOnly: true,
        allowAttachments: reply.attachedImgs > 0,
        lastSubmittedPrompt: state.lastSubmittedPrompt,
        autoInjectedPrompts: state.autoInjectedPrompts,
      });
      const sentOk = Boolean(sendRes && (sendRes === true || sendRes.ok)) || adapter.isGenerating(document);
      if (sentOk) {
        pendingToolReply = null;
        state.consecutiveSubmitFails = 0;
        state.lastSubmittedPrompt = formatted;
        state.consecutiveCount += 1;
        state.allowCount = 0;
        state.lastActionAt = Date.now();
        if (state.freqThrottleStreak > 0 || state.adaptiveMinGapSec > 0) {
          state.freqThrottleStreak = 0;
          waitedThrottleKey = '';
          state.healthyTurnsSinceThrottle = Number(state.healthyTurnsSinceThrottle || 0) + 1;
          if (state.healthyTurnsSinceThrottle >= 8 && state.adaptiveMinGapSec > 0) {
            state.adaptiveMinGapSec = Math.max(0, state.adaptiveMinGapSec - 4);
            state.healthyTurnsSinceThrottle = 0;
          }
        }
        // Executing real MCP tools changes external state; reset text stagnation history so repeated
        // verification/status tool calls never falsely trigger identical_response.
        state.previousTexts = [];
        const cleanActedTool = lastTurn ? adapter.extractTurnText(lastTurn) : '';
        markTurnActed(lastTurn, adapter.findModelTurns(document).length, cleanActedTool);
        recordHourlyAction();
        const perfNote = prefetchHits > 0 ? `, ${prefetchHits} prefetched` : '';
        const srcNote = isFromThought ? ' [thought]' : '';
        state.status = 'awaiting_response';
        state.statusReason = `Returned ${calls.length} tool result(s) (${elapsedMs}ms${perfNote})`;
        addLog('continue', `Executed ${calls.length} <rebound_call> tool(s)${srcNote} (${elapsedMs}ms${perfNote})`, !anyErr);
        setTimeout(() => {
          runChatDomEnhancement();
          if (lastTurn && lastTurn === lastProcessedEl) {
            lastProcessedRaw = lastTurn.textContent || '';
          }
          render();
        }, 500);
      } else {
        // Only the send is retried. Let the loop look at this turn again.
        seenTurnKeys.delete(turnKey);
        lastProcessedEl = null;
        lastProcessedRaw = '';
        if (reply.attachedImgs > 0) ignoreOwnStagedFiles();
        state.consecutiveSubmitFails = Number(state.consecutiveSubmitFails || 0) + 1;
        if (state.consecutiveSubmitFails < 3) {
          state.status = 'waiting';
          state.statusReason = `Transient tool-result submit retry (${state.consecutiveSubmitFails}/2): ${(sendRes && sendRes.reason) || 'composer busy'}`;
          addLog('retry', state.statusReason, true);
          retryToolReplyLater(reply, 2500);
        } else {
          stopNow((sendRes && sendRes.reason) || 'Could not submit <rebound_results>', true);
        }
      }
      render();
      return sentOk;
    }

    // Files we staged ourselves must not look like a draft of the user while their message is retried.
    function ignoreOwnStagedFiles() {
      const staged = inspectLiveDraft(false);
      if (staged.hasDraft && staged.kind === 'attachment') state.dismissedDraftSig = staged.signature;
    }

    function notifyAgentAskIfNeeded(reason, key, text) {
      const k = String(key || '').trim();
      if (!k || notifiedAskTurnKeys.has(k) || !hasBridgeTransport()) return;
      notifiedAskTurnKeys.add(k);
      if (notifiedAskTurnKeys.size > 60) {
        notifiedAskTurnKeys.delete(notifiedAskTurnKeys.values().next().value);
      }
      const chatTitle = typeof adapter.detectConversationTitle === 'function'
        ? String(adapter.detectConversationTitle(document) || '').trim()
        : '';
      const msg = {
        type: 'NOTIFY_AGENT_ASK',
        source: adapter.label || 'Web Agent',
        chatTitle,
        turnKey: k,
        reason: reason || 'ask',
        snippet: extractAskSnippet(text),
      };
      // 3 retries (5s, 10s, 15s), then forget the key so a later pass can try again.
      const send = left => sendToolBridgeMsg(msg)
        .then(r => { if (!r || r.ok === false || r.reason === 'extension_only') throw new Error('not sent'); })
        .catch(() => {
          if (left > 0) setTimeout(() => send(left - 1), 5000 * (4 - left));
          else notifiedAskTurnKeys.delete(k);
        });
      send(3);
    }
    const consumedAttachmentIds = new Set();
    const attachedTurnKeys = new Set();
    const attachFailCounts = new Map();
    const extractedTurnKeys = new Set();
    const clickedAllowButtons = new WeakMap();
    let lastProcessedEl = null;
    let lastProcessedRaw = '';
    let lastActedTurnEl = null;
    let lastActedTurnCount = 0;
    let lastActedTurnHash = '';
    let liveWatchdog = { mode: '', lastDomSig: '', sinceMs: 0 };
    let stalePendingUserSig = '';
    let staleGeneratingSig = '';
    function resetLiveWatchdog() {
      liveWatchdog = { mode: '', lastDomSig: '', sinceMs: 0 };
    }
    function buildLiveDomProbe() {
      const turnsNow = adapter.findModelTurns(document);
      const usersNow = typeof adapter.findUserTurns === 'function' ? adapter.findUserTurns(document) : [];
      const lastModel = turnsNow.length ? turnsNow[turnsNow.length - 1] : null;
      const lastRaw = lastModel ? String(lastModel.textContent || '') : '';
      const lastUser = usersNow.length ? usersNow[usersNow.length - 1] : null;
      const lastUserRaw = lastUser ? String(lastUser.textContent || '').trim() : '';
      const activeThoughtText = typeof adapter.extractActiveThoughtText === 'function'
        ? adapter.extractActiveThoughtText(document)
        : '';
      const thoughtInfo = (activeThoughtText && CA && typeof CA.summarizeLiveThoughtActivity === 'function')
        ? CA.summarizeLiveThoughtActivity(activeThoughtText)
        : { active: false, len: activeThoughtText.length, hash: activeThoughtText ? fnv1aHex(activeThoughtText.slice(-400)) : '', summary: '' };
      return {
        turnCount: turnsNow.length,
        userCount: usersNow.length,
        lastTurnLen: lastRaw.length,
        lastTurnHash: lastRaw ? fnv1aHex(lastRaw.slice(-400)) : '',
        userSig: `${usersNow.length}:${lastUserRaw ? fnv1aHex(lastUserRaw.slice(-240)) : ''}`,
        hasStopButton: Boolean(typeof adapter.findStopButton === 'function' && adapter.findStopButton(document)),
        activeThoughtText,
        thoughtLen: Number(thoughtInfo.len || 0),
        thoughtHash: String(thoughtInfo.hash || ''),
        thoughtSummary: String(thoughtInfo.summary || ''),
      };
    }
    function markTurnActed(turnEl, turnCount, cleanText) {
      lastActedTurnEl = turnEl || null;
      lastActedTurnCount = Number(turnCount || 0);
      lastActedTurnHash = cleanText ? fnv1aHex(cleanText) : '';
      resetLiveWatchdog();
      stalePendingUserSig = '';
      staleGeneratingSig = '';
    }
    function clearActedTurn() {
      lastActedTurnEl = null;
      lastActedTurnCount = 0;
      lastActedTurnHash = '';
    }
    function isSameActedTurn(lastTurn, turnCount, cleanText) {
      if (!lastActedTurnEl || !lastTurn || lastTurn !== lastActedTurnEl) return false;
      if (Number(turnCount || 0) > lastActedTurnCount) return false;
      const curHash = cleanText ? fnv1aHex(cleanText) : '';
      if (lastActedTurnHash && curHash && curHash !== lastActedTurnHash) return false;
      return true;
    }
    let limitLostUserSig = ''; // our last message, when the limit fell before it was answered: no answer will come
    let pendingSettleSig = '';
    let pendingSettleDueAt = 0;
    let pendingAllowDueAt = 0;
    let waitedTurnKey = '';
    let waitedThrottleKey = '';
    let settleTimer = null;
    let allowTimer = null;
    let delayTimer = null;
    let mutationTimer = null;
    let watchTimer = null;
    let observer = null;

    function addLog(kind, label, ok) {
      state.log.unshift({ ts: new Date().toLocaleTimeString(), kind, label, ok: ok !== false });
      if (state.log.length > 25) state.log.length = 25;
      render();
    }

    function clearDelayState() {
      state.delayUntil = 0;
      state.delayTotalSec = 0;
      state.delayReason = '';
      state.delayTurnKey = '';
      state.delayIsAsyncWait = false;
      state.delayIsRateLimit = false;
      state.delayIsFrequencyThrottle = false;
      state.delayIsHourlyCap = false;
      state.delayResetLabel = '';
      if (delayTimer) {
        clearTimeout(delayTimer);
        delayTimer = null;
      }
    }

    function clearTimers() {
      pendingSettleDueAt = 0;
      pendingAllowDueAt = 0;
      resetLiveWatchdog();
      stalePendingUserSig = '';
      staleGeneratingSig = '';
      clearDelayState();
      if (settleTimer) {
        clearTimeout(settleTimer);
        settleTimer = null;
      }
      if (allowTimer) {
        clearTimeout(allowTimer);
        allowTimer = null;
      }
      if (mutationTimer) {
        clearTimeout(mutationTimer);
        mutationTimer = null;
      }
    }

    function snapshotCurrentTurns() {
      seenTurnKeys.clear();
      lastProcessedEl = null;
      lastProcessedRaw = '';
      clearActedTurn();
      const turns = adapter.findModelTurns(document);
      turns.forEach((el, idx) => {
        const txt = adapter.extractTurnText(el);
        if (txt) seenTurnKeys.add(makeTurnKey(el, idx, txt));
      });
    }

    function takeFlight() {
      return { epoch: actionEpoch, url: location.href };
    }

    /** After any wait: nobody stopped Auto and the chat is still the one the work started in. */
    function canStillAct(flight) {
      if (flight.epoch !== actionEpoch) return false;
      return state.enabled ? guardConversationScope() : isSameConversationUrl(flight.url, location.href);
    }

    function whyCancelled(flight) {
      return isSameConversationUrl(flight.url, location.href) ? 'Auto was stopped' : 'the conversation changed';
    }

    /** The last message of the chat is ours and nothing came back. */
    function lastMessageUnanswered() {
      const users = typeof adapter.findUserTurns === 'function' ? adapter.findUserTurns(document) : [];
      const answers = adapter.findModelTurns(document);
      const mine = users[users.length - 1];
      const answer = answers[answers.length - 1];
      if (!mine || !answer) return Boolean(mine);
      return Boolean(typeof mine.compareDocumentPosition === 'function' && (mine.compareDocumentPosition(answer) & 2));
    }

    /** The closing is being written by a free model: until it is given up on, a limit banner speaks of the other model. */
    function closingOnFreeModel() {
      return Boolean(state.modelChange && state.sessionWrapUpSent && !(stalePendingUserSig && stalePendingUserSig === buildLiveDomProbe().userSig));
    }

    function currentRateLimit() {
      if (typeof adapter.detectRateLimit !== 'function' || closingOnFreeModel()) return null;
      return adapter.detectRateLimit(document);
    }

    function waitingForAnswer() {
      if (closingOnFreeModel()) return lastMessageUnanswered();
      return typeof adapter.hasPendingUnansweredUserTurn === 'function' && adapter.hasPendingUnansweredUserTurn(document);
    }

    /** The closing was answered by another model: the user finds back the one they had chosen. */
    function giveModelBack() {
      const change = state.modelChange;
      if (!change) return;
      state.modelChange = null;
      if (change.from.id === change.to.id) return;
      Promise.resolve(adapter.putModelBack(document, change)).then(done => {
        if (done === 'kept') return; // the user chose another one since
        addLog('info', done ? `Model put back: ${change.from.label}` : `Could not put the model back (${change.from.label})`, Boolean(done));
      }).catch(err => addLog('info', `Could not put the model back (${change.from.label}): ${(err && err.message) || err}`, false));
    }

    function stopNow(reason, isErr) {
      actionEpoch += 1;
      state.enabled = false;
      state.pausedByManualStop = false;
      state.rateLimitJustCleared = false;
      state.inFlight = false;
      state.mcpBusySince = 0;
      state.status = 'stopped';
      state.statusReason = reason || 'Stopped by user';
      clearActedTurn();
      clearSafePending();
      clearTimers();
      disconnectObserver();
      addLog('stop', state.statusReason, !isErr);
      giveModelBack();
      render();
    }

    function pauseAfterManualStop(reason) {
      actionEpoch += 1;
      state.enabled = false;
      state.pausedByManualStop = true;
      state.inFlight = false;
      state.mcpBusySince = 0;
      state.composerDraftArmed = false;
      state.queuedDraftSig = '';
      state.queuedDraftAt = 0;
      state.idleDraftSince = 0;
      state.idleDraftRemainingSec = 0;
      state.idleDraftPausedSig = '';
      state.status = 'paused_manual_stop';
      state.statusReason = reason || 'Paused: you stopped the response (send a message to resume)';
      clearSafePending();
      clearTimers();
      disconnectObserver();
      snapshotCurrentTurns();
      addLog('stop', state.statusReason, true);
      giveModelBack();
      render();
    }

    function guardConversationScope() {
      const curUrl = location.href;
      if (curUrl === state.lastUrl) return true;
      const prevUrl = state.lastUrl;
      state.lastUrl = curUrl;
      // From a blank page the address alone cannot tell the thread just created from an old one being opened:
      // it is ours only if something was sent from here, or if an exchange was already visible here.
      const isThreadStartedHere = getChatConversationKey(prevUrl) === getChatConversationKey(curUrl) ||
        isBlankChatUrl(curUrl) ||
        blankPageHadTurns ||
        Math.max(Number(state.lastUserSubmitAt || 0), Number(state.lastActionAt || 0)) >= scopeSinceMs ||
        adapter.isGenerating(document);
      if (isThreadStartedHere && isSameConversationUrl(prevUrl, curUrl) && isSameConversationUrl(state.boundConversationUrl, curUrl)) {
        state.boundConversationUrl = curUrl;
        return true;
      }
      pendingToolReply = null;
      pendingAttachSend = null;
      state.boundConversationUrl = curUrl;
      state.consecutiveCount = 0;
      state.consecutiveRetries = 0;
      state.amnesiaRecoveryCount = 0;
      state.allowCount = 0;
      state.asyncWaitStreak = 0;
      state.freqThrottleStreak = 0;
      state.adaptiveMinGapSec = 0;
      state.healthyTurnsSinceThrottle = 0;
      state.toolPollStreak = 0;
      state.lastToolCallSig = '';
      state.lastToolResultPayload = '';
      state.mcpBusySince = 0;
      state.composerDraftArmed = false;
      state.queuedDraftSig = '';
      state.queuedDraftAt = 0;
      state.idleDraftSince = 0;
      state.idleDraftRemainingSec = 0;
      state.idleDraftPausedSig = '';
      state.sessionWrapUpSent = false;
      state.rateLimitJustCleared = false;
      state.toolBridgeArmed = false;
      state.toolBridgeArmedProjects = [];
      state.toolBridgeArmedAtMs = 0;
      state.pendingToolCalls = null;
      clearSafePending();
      if (chatFileCache) chatFileCache.clear();
      if (chatPrefetchCache) chatPrefetchCache.clear();
      lastThoughtDriftKey = '';
      lastThoughtDriftAt = 0;
      seenToolTurnKeys.clear();
      chatCallStatuses.clear();
      waitedTurnKey = '';
      waitedThrottleKey = '';
      state.previousTexts = [];
      attachedTurnKeys.clear();
      extractedTurnKeys.clear();
      snapshotCurrentTurns();
      stopNow('Paused: switched conversation', false);
      return false;
    }

    function disconnectObserver() {
      if (observer) {
        observer.disconnect();
        observer = null;
      }
      if (watchTimer) {
        clearInterval(watchTimer);
        watchTimer = null;
      }
    }

    function connectObserver() {
      if (!observer) {
        const target = document.body || document.documentElement;
        if (target) {
          observer = new MutationObserver(muts => {
            if (!state.enabled) return;
            if (muts.every(m => m.target && host.contains(m.target))) return;
            if (mutationTimer) clearTimeout(mutationTimer);
            mutationTimer = setTimeout(() => {
              mutationTimer = null;
              evaluatePage().catch(() => {});
            }, 160);
          });
          observer.observe(target, { childList: true, subtree: true, characterData: true });
        }
      }
      if (!watchTimer) {
        // Lightweight heartbeat ONLY while enabled: catches Stop->Send attribute flips and late buttons without observing attributes globally.
        watchTimer = setInterval(() => {
          if (!state.enabled) return;
          evaluatePage().catch(() => {});
        }, 850);
      }
    }

    function recordAutoInjectedPrompt(promptText) {
      const p = String(promptText || '').trim();
      if (!p) return;
      state.lastSubmittedPrompt = p;
      const norm = normalizeForCompare(p);
      if (!norm) return;
      const list = Array.isArray(state.autoInjectedPrompts) ? state.autoInjectedPrompts : [];
      if (!list.some(x => normalizeForCompare(x) === norm)) {
        list.push(p);
        if (list.length > 8) list.shift();
      }
      state.autoInjectedPrompts = list;
    }

    function inspectLiveDraft(inPostSubmitGrace) {
      // Detect programmatic/dictation text mutations in the composer (e.g. Web Speech / OS voice typing)
      // that do not dispatch trusted keyboard input events.
      if (!state.inFlight && !inPostSubmitGrace && typeof adapter.findComposer === 'function') {
        const compNow = adapter.findComposer(document);
        const curRaw = compNow ? getEditableText(compNow) : '';
        if (state.lastObservedComposerText !== null && curRaw && curRaw !== state.lastObservedComposerText) {
          const isStale = isStaleAutoContinueText(curRaw, '', state.lastSubmittedPrompt || '', state.autoInjectedPrompts || []);
          const isPostSub = Boolean(
            state.lastUserSubmitAt &&
            (Date.now() - state.lastUserSubmitAt < 8000) &&
            state.lastUserSubmittedText &&
            normalizeForCompare(curRaw) === normalizeForCompare(state.lastUserSubmittedText)
          );
          if (!isStale && !isPostSub) {
            state.lastComposerInputAt = Date.now();
            state.dismissedDraftSig = '';
          }
        }
        state.lastObservedComposerText = curRaw;
      }
      return inspectComposerDraft(document, adapter, {
        now: Date.now(),
        inPostSubmitGrace: Boolean(inPostSubmitGrace),
        lastComposerInputAt: state.lastComposerInputAt,
        lastVoiceBtnClickAt: state.lastVoiceBtnClickAt,
        lastComposerAttachAt: state.lastComposerAttachAt,
        lastUserSubmitAt: state.lastUserSubmitAt,
        lastUserSubmittedText: state.lastUserSubmittedText,
        lastSubmittedPrompt: state.lastSubmittedPrompt,
        autoInjectedPrompts: state.autoInjectedPrompts,
        dismissedDraftSig: state.dismissedDraftSig,
      });
    }

    function formatDraftReason(info) {
      if (!info || !info.hasDraft) return '';
      if (info.isDictating) {
        return info.hasText
          ? `Waiting: voice dictation active ("${info.preview || 'speaking'}")`
          : (info.dictationDetail ? `Waiting: voice dictation active (${info.dictationDetail})` : 'Waiting: voice dictation active...');
      }
      if (info.uploading) {
        return 'Waiting: attachment still uploading...';
      }
      if (info.kind === 'mixed') {
        if (info.isTyping) return 'Waiting: typing draft with attachment';
        return info.preview
          ? `Waiting: draft + attachment ("${info.preview}")`
          : 'Waiting: unsent draft + attachment in composer';
      }
      if (info.kind === 'attachment') {
        return info.preview
          ? `Waiting: attachment in composer (${info.source}: ${info.preview})`
          : 'Waiting: unsent attachment in composer';
      }
      if (info.isTyping) {
        return 'Waiting: typing draft in composer';
      }
      return info.preview
        ? `Waiting: draft in composer ("${info.preview}")`
        : 'Waiting: unsent draft in composer';
    }

    function isComposerFocused() {
      const comp = typeof adapter.findComposer === 'function' ? adapter.findComposer(document) : null;
      const ae = typeof document !== 'undefined' ? document.activeElement : null;
      return Boolean(comp && ae && (ae === comp || (typeof comp.contains === 'function' && comp.contains(ae))));
    }

    async function sendExistingUserDraft(trigger) {
      if (state.inFlight || adapter.isGenerating(document)) return false;
      const draftNow = inspectLiveDraft(false);
      const comp = typeof adapter.findComposer === 'function' ? adapter.findComposer(document) : null;
      const draftTxt = (draftNow && draftNow.text) || (comp ? getEditableText(comp) : '');
      const hasAttachNow = Boolean(
        (draftNow && draftNow.hasAttachment) ||
        (typeof adapter.hasComposerAttachment === 'function' && adapter.hasComposerAttachment(document))
      );
      if ((!draftNow || !draftNow.hasDraft) && !draftTxt && !hasAttachNow) {
        state.composerDraftArmed = false;
        state.queuedDraftSig = '';
        state.queuedDraftAt = 0;
        state.idleDraftSince = 0;
        state.idleDraftRemainingSec = 0;
        state.lastDraftInfo = null;
        return false;
      }
      if (draftNow && (draftNow.uploading || draftNow.isDictating)) {
        return false;
      }
      const initialUserCount = typeof adapter.findUserTurns === 'function' ? adapter.findUserTurns(document).length : 0;
      const didDraftSubmit = () => {
        if (adapter.isGenerating(document)) return true;
        if (typeof adapter.findUserTurns === 'function' && adapter.findUserTurns(document).length > initialUserCount) return true;
        const curTxt = comp ? getEditableText(comp) : '';
        const curAtt = typeof adapter.hasComposerAttachment === 'function' && adapter.hasComposerAttachment(document);
        if (draftTxt && !curTxt && (!hasAttachNow || !curAtt)) return true;
        if (!draftTxt && hasAttachNow && !curAtt) return true;
        return false;
      };
      state.inFlight = true;
      try {
        let submitted = false;
        let submittedFinalText = draftTxt;
        let didMergeContinuation = false;

        // When Auto-Continue is ON and the user has text in the composer (queued while streaming,
        // idle auto-send, or manual Enter/Send), merge their message with the continuation prompt /
        // protocol footer so the model stays in autonomous loop without needing a separate nudge.
        const hasRichChip = Boolean(
          comp && typeof comp.querySelector === 'function' &&
          comp.querySelector('[contenteditable="false"], [data-lexical-decorator="true"]')
        );
        if (state.enabled && draftTxt && !hasRichChip && typeof adapter.submitPrompt === 'function') {
          const turnsNow = adapter.findModelTurns(document);
          const lastTurnEl = turnsNow.length ? turnsNow[turnsNow.length - 1] : null;
          const lastTxtNow = lastTurnEl ? adapter.extractTurnText(lastTurnEl) : '';
          const isTerminalNow = !lastTxtNow ||
            hasExplicitAskTag(lastTxtNow) ||
            hasExplicitDoneTag(lastTxtNow) ||
            (hasExplicitCompletionCue(lastTxtNow) &&
              !hasExplicitContinueCue(lastTxtNow) &&
              !hasUnclosedCodeFence(lastTxtNow) &&
              !hasOpenChecklistItems(lastTxtNow) &&
              !parseWaitDirective(lastTxtNow));
          const usageNow = getLiveUsageQuotaSnapshot(document);
          const snapForMerge = {
            lastTurnText: lastTxtNow,
            groundTruth: state.groundTruth,
            usageQuota: usageNow,
            contextPct: usageNow ? usageNow.pct : 0,
            chatTitle: typeof adapter.detectConversationTitle === 'function' ? adapter.detectConversationTitle(document) : '',
          };
          // Near the limit the continuation is the closing instruction: never add it to what the user asks for.
          const isNearLimit = resolveEffectiveUsageQuota(snapForMerge, state, state.consecutiveCount + 1).triggered;
          const baseCont = isTerminalNow || isNearLimit ? '' : buildContinuationPrompt(snapForMerge, state, state.consecutiveCount + 1);
          const mergedRes = mergeUserMessageWithContinuation(draftTxt, baseCont, {
            isTerminalTurn: isTerminalNow,
            lastTurnText: lastTxtNow,
            lastSubmittedPrompt: state.lastSubmittedPrompt,
            extraStaleList: state.autoInjectedPrompts,
          });
          if (mergedRes.merged && mergedRes.text) {
            recordAutoInjectedPrompt(mergedRes.text);
            const mSendRes = await adapter.submitPrompt(document, mergedRes.text, {
              allowNonEmpty: true,
              allowAttachments: hasAttachNow,
              autoInjectedPrompts: state.autoInjectedPrompts,
            });
            if (mSendRes && (mSendRes === true || mSendRes.ok)) {
              submitted = true;
              submittedFinalText = mergedRes.text;
              didMergeContinuation = true;
              state.lastSubmittedPrompt = mergedRes.text;
            }
          }
        }

        let sendBtn = !submitted && typeof adapter.findSendButton === 'function' ? adapter.findSendButton(document) : null;
        const isSendConsumed = btn => Boolean(
          btn && (!btn.isConnected || btn.disabled || btn.getAttribute('aria-disabled') === 'true' || !adapter.findSendButton(document))
        );
        if (!submitted && sendBtn) {
          sendBtn.click();
          const clickChecks = hasAttachNow ? 18 : 10;
          for (let i = 0; i < clickChecks; i++) {
            await bgSleep(50);
            if (didDraftSubmit()) { submitted = true; break; }
          }
          // If Gemini consumed/disabled the Send button (or morphed it into Stop), wait a grace window and NEVER click the same (x,y) point again.
          if (!submitted && isSendConsumed(sendBtn)) {
            for (let i = 0; i < 16; i++) {
              await bgSleep(60);
              if (didDraftSubmit()) { submitted = true; break; }
            }
            if (!submitted && isSendConsumed(sendBtn)) {
              submitted = true;
            }
          }
          if (!submitted && !adapter.isGenerating(document) && typeof window !== 'undefined' && typeof window.__reboundCdpSend === 'function') {
            const freshSendBtn = typeof adapter.findSendButton === 'function' ? adapter.findSendButton(document) : null;
            const r = freshSendBtn && typeof freshSendBtn.getBoundingClientRect === 'function' ? freshSendBtn.getBoundingClientRect() : null;
            if (r && r.width > 4 && r.height > 4) {
              await window.__reboundCdpSend({
                type: 'CDP_CLICK_POINT',
                x: r.left + r.width / 2,
                y: r.top + r.height / 2,
                showCursor: false,
              }).catch(() => {});
              for (let i = 0; i < (hasAttachNow ? 14 : 8); i++) {
                await bgSleep(50);
                if (didDraftSubmit()) { submitted = true; break; }
              }
              if (!submitted && isSendConsumed(freshSendBtn)) {
                submitted = true;
              }
            }
          }
        }
        if (!submitted && !adapter.isGenerating(document) && !(sendBtn && isSendConsumed(sendBtn)) && comp && typeof window !== 'undefined' && typeof window.__reboundCdpSend === 'function') {
          if (typeof comp.focus === 'function') comp.focus();
          await window.__reboundCdpSend({ type: 'CDP_DISPATCH_ENTER', ctrlKey: false }).catch(() => {});
          for (let i = 0; i < 10; i++) {
            await bgSleep(50);
            if (didDraftSubmit()) { submitted = true; break; }
          }
        }
        if (!submitted) {
          // Do NOT fake awaiting_response or retry in an infinite 10s loop if the site rejected submission.
          state.queuedDraftSig = '';
          state.queuedDraftAt = 0;
          state.idleDraftSince = 0;
          state.idleDraftRemainingSec = 0;
          state.idleDraftPausedSig = (draftNow && draftNow.signature) || '';
          if (trigger === 'manual_merged') {
            state.manualMergeBypassSig = (draftNow && draftNow.signature) || (draftTxt ? `txt:${fnv1aHex(normalizeForCompare(draftTxt))}` : '');
          }
          state.lastDraftInfo = draftNow && draftNow.hasDraft ? draftNow : null;
          state.status = draftNow && draftNow.kind === 'attachment' ? 'composer_attachment' : 'composer_draft';
          state.statusReason = 'Draft auto-send did not submit — click Send or submit manually';
          addLog('warn', 'Could not submit user draft automatically (paused auto-send for this draft)', false);
          render();
          return false;
        }
        state.composerDraftArmed = false;
        state.queuedDraftSig = '';
        state.queuedDraftAt = 0;
        state.idleDraftSince = 0;
        state.idleDraftRemainingSec = 0;
        state.idleDraftPausedSig = '';
        state.manualMergeBypassSig = '';
        state.lastComposerInputAt = 0;
        state.lastComposerAttachAt = 0;
        state.dismissedDraftSig = '';
        state.lastDraftInfo = null;
        state.lastUserSubmitAt = Date.now();
        state.lastUserSubmittedText = submittedFinalText;
        state.consecutiveCount = 0;
        state.consecutiveRetries = 0;
        state.amnesiaRecoveryCount = 0;
        state.consecutiveSubmitFails = 0;
        state.allowCount = 0;
        state.asyncWaitStreak = 0;
        if (!isUsageNearLimit()) state.sessionWrapUpSent = false;
        state.sessionActivitySinceMs = Date.now();
        waitedTurnKey = '';
        clearDelayState();
        clearActedTurn();
        state.previousTexts = [];
        state.status = 'awaiting_response';
        const mergeNote = didMergeContinuation ? ' + Auto continuation' : '';
        state.statusReason = trigger === 'queued'
          ? `Sent queued draft${mergeNote} — waiting for model response...`
          : trigger === 'idle_auto'
            ? `Auto-sent idle draft${mergeNote} — waiting for model response...`
            : trigger === 'manual_merged'
              ? `Sent message${mergeNote} — waiting for model response...`
              : `Sent user draft${mergeNote} — waiting for model response...`;
        addLog(
          'info',
          trigger === 'queued'
            ? `Sent queued user draft${mergeNote} automatically — resuming`
            : trigger === 'idle_auto'
              ? `Auto-sent idle user draft${mergeNote} — resuming`
              : trigger === 'manual_merged'
                ? `Sent manual message${mergeNote} — watching`
                : `Sent user draft${mergeNote} — resuming`,
          true
        );
        render();
        setTimeout(() => { evaluatePage().catch(() => {}); }, 600);
        return true;
      } finally {
        state.inFlight = false;
      }
    }

    function setEnabled(next) {
      const want = Boolean(next);
      if (want === state.enabled) return;
      state.enabled = want;
      state.pausedByManualStop = false;
      clearTimers();
      if (want) {
        state.consecutiveCount = 0;
        state.consecutiveRetries = 0;
        state.amnesiaRecoveryCount = 0;
        state.consecutiveSubmitFails = 0;
        state.allowCount = 0;
        state.asyncWaitStreak = 0;
        state.freqThrottleStreak = 0;
        state.toolPollStreak = 0;
        state.mcpBusySince = 0;
        state.sessionWrapUpSent = false;
        state.closingDue = '';
        state.freeModelSearchedUntil = 0;
        state.justEnabled = true;
        state.rateLimitJustCleared = false;
        state.dismissedDraftSig = '';
        state.queuedDraftSig = '';
        state.queuedDraftAt = 0;
        state.idleDraftSince = 0;
        state.idleDraftRemainingSec = 0;
        state.idleDraftPausedSig = '';
        state.lastDraftInfo = null;
        state.sessionActivitySinceMs = Date.now();
        state.lastUrl = location.href;
        state.boundConversationUrl = location.href;
        scopeSinceMs = Date.now();
        blankPageHadTurns = false;
        waitedTurnKey = '';
        waitedThrottleKey = '';
        state.previousTexts = [];
        state.status = 'watching';
        state.statusReason = 'Watching for turn end';
        lastProcessedEl = null;
        lastProcessedRaw = '';
        clearActedTurn();
        const draftInit = inspectLiveDraft(false);
        state.composerDraftArmed = Boolean(draftInit.hasDraft);
        state.lastDraftInfo = draftInit.hasDraft ? draftInit : null;
        // Allow immediate evaluation of the currently visible last turn (e.g. already showing a "Yes, Please" or continue cue).
        const turnsNow = adapter.findModelTurns(document);
        if (turnsNow.length) {
          const li = turnsNow.length - 1;
          const lt = adapter.extractTurnText(turnsNow[li]);
          if (lt) seenTurnKeys.delete(makeTurnKey(turnsNow[li], li, lt));
        }
        connectObserver();
        addLog('info', `Enabled on ${adapter.label} (max ${state.maxConsecutive})`, true);
        evaluatePage().catch(() => {});
      } else {
        actionEpoch += 1;
        state.justEnabled = false;
        state.status = 'off';
        state.statusReason = '';
        clearSafePending();
        disconnectObserver();
        addLog('info', 'Paused by user', true);
      }
      render();
    }

    function getAllowButtonOpts() {
      const tm = String(
        (state.groundTruth && state.groundTruth.trustMode) ||
        (state.rawGroundTruth && state.rawGroundTruth.trustMode) ||
        ''
      ).trim().toLowerCase();
      return {
        trustMode: tm,
        preferAlwaysAllow: Boolean(state.preferAlwaysAllow || tm === 'full'),
      };
    }

    async function evaluatePage() {
      if (!state.enabled || state.inFlight) return;

      if (!guardConversationScope()) return;
      if (!blankPageHadTurns && isBlankChatUrl(location.href)) {
        blankPageHadTurns = Boolean(adapter.findModelTurns(document).length || (typeof adapter.findUserTurns === 'function' && adapter.findUserTurns(document).length));
      }

      // 0. Account Shield Layer 1: critical hard-stop on suspension / policy violation / CAPTCHA / unusual activity.
      if (typeof adapter.detectAccountRisk === 'function') {
        const earlyRisk = adapter.detectAccountRisk(document);
        if (earlyRisk && earlyRisk.critical) {
          handleCriticalAccountRisk(earlyRisk, 'eval');
          return;
        }
        // Banner gone: the next one of the same kind must notify again.
        for (const k of notifiedAskTurnKeys) if (k.endsWith(':eval')) notifiedAskTurnKeys.delete(k);
      }
      if (state.accountGuard && state.accountGuard.locked && Number(state.accountGuard.lockedUntilMs || 0) > Date.now()) {
        stopNow(`Account Shield locked: ${state.accountGuard.lockReason || 'account safety lock'}`, true);
        return;
      }

      // 1. Check Allow / Autoriser permission buttons FIRST — they often appear MID-TURN while isGenerating is true.
      if (state.autoAllow && typeof adapter.findAllowButton === 'function') {
        const allowBtn = adapter.findAllowButton(document, getAllowButtonOpts());
        const lastClicked = allowBtn ? Number(clickedAllowButtons.get(allowBtn) || 0) : 0;
        const freshBtn = Boolean(allowBtn && (!lastClicked || Date.now() - lastClicked > 3000));
        if (freshBtn) {
          if (state.safeMode) {
            const btnLabel = cleanButtonLabel(allowBtn) || 'Allow';
            const sKey = `safe:allow:${fnv1aHex(btnLabel)}`;
            if (!state.safePending || state.safePending.buttonKind !== 'allow' || highlightedSafeBtn !== allowBtn) {
              highlightSafeButton(allowBtn);
              state.safePending = {
                kind: 'highlight_button',
                buttonKind: 'allow',
                action: 'click_allow',
                turnKey: sKey,
                reason: 'safe_pause_allow',
                prompt: '',
                buttonLabel: btnLabel,
                createdAt: Date.now(),
              };
              state.status = 'safe_pending';
              state.statusReason = `Safe mode: click "${btnLabel}"`;
              addLog('ask', state.statusReason, true);
              notifyAgentAskIfNeeded('safe_allow', sKey, `Safe mode paused: click "${btnLabel}" to approve tool access.`);
              render();
            }
            return;
          }
          if (state.allowCount >= state.maxAutoAllows) {
            stopNow(`Auto-stopped: max_auto_allows_reached (${state.maxAutoAllows})`, true);
            return;
          }
          const allowCap = checkHourlyCap(state.hourlyActionTimestamps, state.hourlyCap, Date.now());
          state.hourlyActionTimestamps = allowCap.timestamps;
          if (!allowCap.allowed) {
            gateAndArmHourlyCap('allow');
            return;
          }
          const sinceAllow = Date.now() - state.lastAllowAt;
          const waitMs = sinceAllow < state.allowCooldownMs
            ? (state.allowCooldownMs - sinceAllow + 60)
            : state.allowSettleMs;
          if (!allowTimer) {
            state.status = 'allowing';
            state.statusReason = `Accepting "${cleanButtonLabel(allowBtn) || 'Allow'}"...`;
            render();
            pendingAllowDueAt = Date.now() + waitMs;
            allowTimer = setTimeout(() => {
              allowTimer = null;
              pendingAllowDueAt = 0;
              clickAllowAfterSettle().catch(() => {});
            }, waitMs);
          }
          return;
        }
      }

      const rawGenerating = adapter.isGenerating(document);
      let generating = rawGenerating;
      const liveProbe = buildLiveDomProbe();
      const liveGenSig = `${liveProbe.turnCount}:${liveProbe.lastTurnLen}:${liveProbe.lastTurnHash}:${liveProbe.thoughtLen}:${liveProbe.thoughtHash}`;
      if (staleGeneratingSig && (liveProbe.hasStopButton || liveGenSig !== staleGeneratingSig)) {
        staleGeneratingSig = '';
      }
      if (generating) {
        const curGenSig = liveGenSig;
        if (!liveProbe.hasStopButton && staleGeneratingSig && staleGeneratingSig === curGenSig) {
          generating = false;
        } else {
          const wdGen = evaluateStuckLiveWatchdog(
            {
              mode: 'generating',
              isGenerating: true,
              hasStopButton: liveProbe.hasStopButton,
              turnCount: liveProbe.turnCount,
              userCount: liveProbe.userCount,
              lastTurnLen: liveProbe.lastTurnLen,
              lastTurnHash: liveProbe.lastTurnHash,
              thoughtLen: liveProbe.thoughtLen,
              thoughtHash: liveProbe.thoughtHash,
            },
            liveWatchdog
          );
          liveWatchdog = wdGen.tracker;
          if (wdGen.action === 'clear_stale_generating') {
            staleGeneratingSig = curGenSig;
            generating = false;
            addLog('info', `Unstuck from Live: ${wdGen.reason}`, true);
          }
        }
      }
      if (generating) {
        stalePendingUserSig = '';
        if (state.safePending) clearSafePending({ markSeen: state.safePending.buttonKind !== 'allow' });
        // Keep lastActedTurnEl intact across brief isGenerating() flickers until a genuinely new model turn mounts
        // (prevents false Auto-stopped: identical_response when streaming pauses/flickers before the new turn appears).
        if (lastActedTurnEl) {
          const genTurns = adapter.findModelTurns(document);
          const genLast = genTurns.length ? genTurns[genTurns.length - 1] : null;
          if (!genLast || genLast !== lastActedTurnEl || genTurns.length > lastActedTurnCount) {
            clearActedTurn();
          }
        }
        pendingSettleDueAt = 0;
        state.mcpBusySince = 0;
        state.idleDraftSince = 0;
        state.idleDraftRemainingSec = 0;
        clearDelayState();
        if (settleTimer) {
          clearTimeout(settleTimer);
          settleTimer = null;
        }
        if (state.queuedDraftSig) {
          const liveQ = inspectLiveDraft(false);
          if (!liveQ.hasDraft || liveQ.signature !== state.queuedDraftSig) {
            state.queuedDraftSig = '';
            state.queuedDraftAt = 0;
            render();
          }
        }
        if (liveProbe.activeThoughtText) {
          maybeSpeculativePrefetchFromThought(liveProbe.activeThoughtText);
          const interrupted = await maybeInterruptThoughtDrift(liveProbe.activeThoughtText, liveProbe);
          if (interrupted) return;
        }
        const thoughtLabel = liveProbe.thoughtSummary ? `Thinking: ${liveProbe.thoughtSummary}` : 'Model responding...';
        const genReason = state.queuedDraftSig
          ? `${thoughtLabel} (draft queued to send next)`
          : thoughtLabel;
        if (state.status !== 'generating' || state.statusReason !== genReason) {
          state.status = 'generating';
          state.statusReason = genReason;
          render();
        }
        return;
      }

      const hasActiveRateLimitNow = Boolean(currentRateLimit());
      const hasActiveErrNow = Boolean(typeof adapter.detectErrorText === 'function' && adapter.detectErrorText(document));
      if (stalePendingUserSig && liveProbe.userSig !== stalePendingUserSig) {
        stalePendingUserSig = '';
      }
      const rawPendingUser = Boolean(
        !hasActiveRateLimitNow &&
        !hasActiveErrNow &&
        !waitedThrottleKey &&
        waitingForAnswer()
      );
      let pendingUserActive = rawPendingUser &&
        !(stalePendingUserSig && stalePendingUserSig === liveProbe.userSig) &&
        !(limitLostUserSig && limitLostUserSig === liveProbe.userSig);
      if (pendingUserActive) {
        const wdPending = evaluateStuckLiveWatchdog(
          {
            mode: 'pending_user',
            isGenerating: false,
            hasStopButton: false,
            turnCount: liveProbe.turnCount,
            userCount: liveProbe.userCount,
            lastTurnLen: liveProbe.lastTurnLen,
            lastTurnHash: liveProbe.lastTurnHash,
            thoughtLen: liveProbe.thoughtLen,
            thoughtHash: liveProbe.thoughtHash,
          },
          liveWatchdog
        );
        liveWatchdog = wdPending.tracker;
        if (wdPending.action === 'clear_stale_pending_user') {
          stalePendingUserSig = liveProbe.userSig;
          pendingUserActive = false;
          clearActedTurn();
          addLog('info', `Unstuck from Live: ${wdPending.reason}`, true);
          if (state.status === 'awaiting_response' || state.status === 'generating') {
            state.status = 'watching';
            state.statusReason = 'No response started — watching';
            render();
          }
        }
      }
      if (pendingUserActive) {
        if (state.safePending) clearSafePending({ markSeen: state.safePending.buttonKind !== 'allow' });
        pendingSettleDueAt = 0;
        state.idleDraftSince = 0;
        state.idleDraftRemainingSec = 0;
        clearDelayState();
        if (settleTimer) {
          clearTimeout(settleTimer);
          settleTimer = null;
        }
        if (state.queuedDraftSig) {
          const liveQ = inspectLiveDraft(false);
          if (!liveQ.hasDraft || liveQ.signature !== state.queuedDraftSig) {
            state.queuedDraftSig = '';
            state.queuedDraftAt = 0;
            render();
          }
        }
        if (liveProbe.activeThoughtText) {
          maybeSpeculativePrefetchFromThought(liveProbe.activeThoughtText);
        }
        const awaitBase = liveProbe.thoughtSummary
          ? `Thinking: ${liveProbe.thoughtSummary}`
          : 'Waiting for model response...';
        const awaitReason = state.queuedDraftSig
          ? `${awaitBase} (draft queued to send next)`
          : awaitBase;
        if (state.status !== 'awaiting_response' || state.statusReason !== awaitReason) {
          state.status = 'awaiting_response';
          state.statusReason = awaitReason;
          render();
        }
        return;
      }

      if (state.safePending) {
        const sp = state.safePending;
        if (sp.kind === 'prefill_draft') {
          const curComp = adapter.findComposer(document);
          const curTxt = curComp ? getEditableText(curComp) : '';
          if (!curTxt) {
            clearSafePending({ markSeen: true });
          } else {
            const freshSend = typeof adapter.findSendButton === 'function' ? adapter.findSendButton(document) : null;
            if (freshSend && highlightedSafeBtn !== freshSend) {
              highlightSafeButton(freshSend);
              sp.buttonLabel = cleanButtonLabel(freshSend) || 'Send';
              state.statusReason = `Safe mode: draft ready — click "${sp.buttonLabel}"`;
            }
            state.status = 'safe_pending';
            render();
            return;
          }
        } else if (sp.kind === 'highlight_button') {
          if (highlightedSafeBtn && highlightedSafeBtn.isConnected && isVisible(highlightedSafeBtn)) {
            state.status = 'safe_pending';
            render();
            return;
          }
          clearSafePending();
        } else if (sp.kind === 'pause_only') {
          state.status = 'safe_pending';
          render();
          return;
        }
      }

      const inPostSubmitGrace = Boolean(state.lastUserSubmitAt && (Date.now() - state.lastUserSubmitAt < 2200));
      const draftInfo = inspectLiveDraft(inPostSubmitGrace);
      const qDecision = resolveQueuedDraftAction(draftInfo, {
        queuedDraftSig: state.queuedDraftSig,
        autoSendIdleDraft: Boolean(state.autoSendIdleDraft && !state.safeMode),
        idleDraftSince: state.idleDraftSince,
        idleDraftDelaySec: state.idleDraftDelaySec,
        idleDraftPausedSig: state.idleDraftPausedSig,
        now: Date.now(),
        isGenerating: false,
        pendingUserTurn: false,
        composerFocused: isComposerFocused(),
      });
      if (qDecision.clearQueue) {
        state.queuedDraftSig = '';
        state.queuedDraftAt = 0;
      }
      if (qDecision.resetIdleClock) {
        state.idleDraftSince = 0;
        state.idleDraftRemainingSec = 0;
      }
      if (qDecision.action === 'send_queued' || qDecision.action === 'send_idle') {
        pendingSettleDueAt = 0;
        if (settleTimer) {
          clearTimeout(settleTimer);
          settleTimer = null;
        }
        await sendExistingUserDraft(qDecision.action === 'send_queued' ? 'queued' : 'idle_auto');
        return;
      }
      if (draftInfo.hasDraft) {
        const turnsAtt = adapter.findModelTurns(document);
        const lastAttTxt = turnsAtt.length ? adapter.extractTurnText(turnsAtt[turnsAtt.length - 1]) : '';
        const isTerminalTurn = hasExplicitAskTag(lastAttTxt) ||
          hasExplicitDoneTag(lastAttTxt) ||
          (hasExplicitCompletionCue(lastAttTxt) &&
            !hasExplicitContinueCue(lastAttTxt) &&
            !hasUnclosedCodeFence(lastAttTxt) &&
            !hasOpenChecklistItems(lastAttTxt) &&
            !parseWaitDirective(lastAttTxt));
        if (draftInfo.isDictating || !isTerminalTurn || qDecision.action === 'wait_queued' || qDecision.action === 'countdown_idle') {
          pendingSettleDueAt = 0;
          if (settleTimer) {
            clearTimeout(settleTimer);
            settleTimer = null;
          }
          if (qDecision.action === 'countdown_idle') {
            if (qDecision.startIdleClock) state.idleDraftSince = Date.now();
            state.idleDraftRemainingSec = qDecision.remainingSec;
          }
          state.lastDraftInfo = draftInfo;
          const nextStatus = qDecision.action === 'wait_queued'
            ? 'composer_queued'
            : (draftInfo.kind === 'attachment' ? 'composer_attachment' : 'composer_draft');
          const nextReason = qDecision.action === 'wait_queued'
            ? `Queued draft ("${draftInfo.preview || 'draft'}") — waiting for ${draftInfo.isDictating ? 'voice dictation' : (draftInfo.uploading ? 'upload' : 'typing pause')}`
            : qDecision.action === 'countdown_idle'
              ? `Auto-sending draft in ${qDecision.remainingSec}s ("${draftInfo.preview || 'draft'}")`
              : formatDraftReason(draftInfo);
          if (state.status !== nextStatus || state.statusReason !== nextReason) {
            state.status = nextStatus;
            state.statusReason = nextReason;
            render();
          }
          if (draftInfo.isDictating) {
            settleTimer = setTimeout(() => {
              settleTimer = null;
              evaluatePage().catch(() => {});
            }, 650);
          } else if (draftInfo.isTyping) {
            const remTypingMs = Math.max(250, 2600 - (Date.now() - state.lastComposerInputAt));
            settleTimer = setTimeout(() => {
              settleTimer = null;
              evaluatePage().catch(() => {});
            }, remTypingMs);
          } else if (qDecision.action === 'countdown_idle' || draftInfo.uploading) {
            settleTimer = setTimeout(() => {
              settleTimer = null;
              evaluatePage().catch(() => {});
            }, 950);
          }
          return;
        }
      } else {
        state.lastDraftInfo = null;
        if (state.composerDraftArmed) state.composerDraftArmed = false;
        state.queuedDraftSig = '';
        state.queuedDraftAt = 0;
        state.idleDraftSince = 0;
        state.idleDraftRemainingSec = 0;
        state.idleDraftPausedSig = '';
      }

      // If we are counting down a smart delay / async wait / rate-limit reset on this turn, update countdown or fire when due
      if (state.delayUntil > 0) {
        const nowTs = Date.now();
        if (state.delayIsRateLimit && !state.delayIsFrequencyThrottle && typeof adapter.detectRateLimit === 'function') {
          const rlStillActive = adapter.detectRateLimit(document);
          if (!rlStillActive) {
            clearDelayState();
            state.rateLimitJustCleared = true;
            addLog('info', 'Rate limit banner cleared — resuming', true);
            await actAfterSettle();
            return;
          }
        }
        if (nowTs < state.delayUntil) {
          const rem = Math.max(1, Math.ceil((state.delayUntil - nowTs) / 1000));
          state.status = 'cooldown';
          state.statusReason = state.delayIsRateLimit
            ? (state.delayResetLabel
              ? `Rate limit · resets at ${state.delayResetLabel} (${formatCountdownCompact(rem)} left)`
              : state.delayIsFrequencyThrottle
                ? `Anti-flood cooldown · waiting ${formatCountdownCompact(rem)} (${state.delayReason})`
                : `Rate limit · waiting ${formatCountdownCompact(rem)}`)
            : state.delayIsHourlyCap
              ? `Hourly cap reached (${state.delayReason}) · waiting ${formatCountdownCompact(rem)}`
              : `Waiting ${rem}s / ${state.delayTotalSec}s (${state.delayReason})`;
          render();
          return;
        }
        const finishedKey = state.delayTurnKey;
        const wasAsync = state.delayIsAsyncWait;
        const wasRateLimit = state.delayIsRateLimit;
        const wasFreqThrottle = state.delayIsFrequencyThrottle;
        clearDelayState();
        if (wasFreqThrottle) {
          waitedThrottleKey = finishedKey || '__throttled__';
        } else if (!wasRateLimit) {
          waitedTurnKey = finishedKey || '__waited__';
        }
        if (wasAsync) {
          state.asyncWaitStreak += 1;
        } else {
          state.asyncWaitStreak = 0;
        }
        await actAfterSettle();
        return;
      }

      const turns = adapter.findModelTurns(document);
      const lastIdx = turns.length - 1;
      const lastTurn = lastIdx >= 0 ? turns[lastIdx] : null;
      const rawText = lastTurn ? (lastTurn.textContent || '') : '';
      const continueBtn = adapter.findContinueButton(document);
      const confirmBtn = typeof adapter.findConfirmButton === 'function' ? adapter.findConfirmButton(document) : null;
      const retryBtn = adapter.findRetryButton(document);
      const errorText = adapter.detectErrorText(document);
      const activeRateLimit = currentRateLimit();

      const hasArmedDraft = Boolean(state.composerDraftArmed && draftInfo.hasDraft);
      const hasQueuedAttach = Boolean(
        state.autoAttach &&
        collectPendingAttachments(state.groundTruth, consumedAttachmentIds).ids.length > 0
      );

      if (lastActedTurnEl) {
        const cleanForActed = lastTurn === lastActedTurnEl ? adapter.extractTurnText(lastTurn) : '';
        if (!isSameActedTurn(lastTurn, turns.length, cleanForActed)) {
          clearActedTurn();
          resetLiveWatchdog();
        } else if (
          !continueBtn &&
          !confirmBtn &&
          !retryBtn &&
          !errorText &&
          !activeRateLimit &&
          !waitedThrottleKey &&
          !hasArmedDraft &&
          !hasQueuedAttach
        ) {
          const wdActed = evaluateStuckLiveWatchdog(
            {
              mode: 'acted_turn',
              isGenerating: false,
              pendingUserTurn: false,
              hasStopButton: false,
              turnCount: liveProbe.turnCount,
              userCount: liveProbe.userCount,
              lastTurnLen: liveProbe.lastTurnLen,
              lastTurnHash: liveProbe.lastTurnHash,
            },
            liveWatchdog
          );
          liveWatchdog = wdActed.tracker;
          if (wdActed.action === 'clear_stale_acted_turn') {
            clearActedTurn();
            addLog('info', `Unstuck from Live: ${wdActed.reason}`, true);
            if (state.status === 'awaiting_response' || state.status === 'generating' || state.status === 'waiting') {
              state.status = 'watching';
              state.statusReason = 'Watching for turn end';
              render();
            }
          } else {
            if (cleanForActed) seenTurnKeys.add(makeTurnKey(lastTurn, lastIdx, cleanForActed));
            lastProcessedEl = lastTurn;
            lastProcessedRaw = rawText;
            if (state.status === 'generating' || state.status === 'waiting') {
              state.status = 'awaiting_response';
              state.statusReason = 'Waiting for model response...';
              render();
            }
            return;
          }
        }
      } else if (liveWatchdog.mode) {
        resetLiveWatchdog();
      }

      // O(1) idle skip when nothing changed and no continue/confirm/retry control, rate limit, busy MCP job, queued attachment, or armed draft is pending
      if (
        state.status !== 'generating' &&
        state.status !== 'mcp_busy' &&
        state.status !== 'composer_attachment' &&
        state.status !== 'composer_draft' &&
        state.status !== 'awaiting_response' &&
        !continueBtn &&
        !confirmBtn &&
        !retryBtn &&
        !errorText &&
        !activeRateLimit &&
        !waitedThrottleKey &&
        !hasArmedDraft &&
        !hasQueuedAttach &&
        lastTurn === lastProcessedEl &&
        rawText === lastProcessedRaw
      ) {
        return;
      }

      const cleanText = lastTurn ? adapter.extractTurnText(lastTurn) : '';
      const turnKey = makeTurnKey(lastTurn, lastIdx, cleanText);

      if (
        state.status !== 'generating' &&
        state.status !== 'mcp_busy' &&
        state.status !== 'composer_attachment' &&
        state.status !== 'composer_draft' &&
        state.status !== 'awaiting_response' &&
        !continueBtn &&
        !confirmBtn &&
        !retryBtn &&
        !errorText &&
        !activeRateLimit &&
        !waitedThrottleKey &&
        !hasArmedDraft &&
        !hasQueuedAttach &&
        seenTurnKeys.has(turnKey)
      ) {
        lastProcessedEl = lastTurn;
        lastProcessedRaw = rawText;
        return;
      }

      const sinceLast = Date.now() - state.lastActionAt;
      if (sinceLast < state.cooldownMs) {
        if (!settleTimer) {
          settleTimer = setTimeout(() => {
            settleTimer = null;
            evaluatePage().catch(() => {});
          }, state.cooldownMs - sinceLast + 80);
        }
        return;
      }

      // Dedicated settle timer after streaming finishes so DOM text is 100% stable before classifying.
      const currentSig = `${turnKey}:${Boolean(continueBtn)}:${Boolean(confirmBtn)}:${Boolean(retryBtn)}`;
      if (!settleTimer || pendingSettleSig !== currentSig) {
        if (settleTimer) clearTimeout(settleTimer);
        pendingSettleSig = currentSig;
        pendingSettleDueAt = Date.now() + state.settleMs;
        if (state.status !== 'mcp_busy' && state.status !== 'composer_draft' && state.status !== 'composer_attachment') {
          state.status = 'waiting';
          state.statusReason = 'Checking turn state...';
          render();
        }
        settleTimer = setTimeout(() => {
          settleTimer = null;
          pendingSettleDueAt = 0;
          actAfterSettle().catch(() => {});
        }, state.settleMs);
      }
    }

    async function clickAllowAfterSettle() {
      if (!state.enabled || !state.autoAllow || state.safeMode || state.inFlight) return;
      if (!guardConversationScope()) return;
      if (typeof adapter.findAllowButton !== 'function') return;
      const allowBtn = adapter.findAllowButton(document, getAllowButtonOpts());
      if (!allowBtn) return;
      const lastClicked = Number(clickedAllowButtons.get(allowBtn) || 0);
      if (lastClicked && Date.now() - lastClicked <= 3000) return;
      if (state.allowCount >= state.maxAutoAllows) {
        stopNow(`Auto-stopped: max_auto_allows_reached (${state.maxAutoAllows})`, true);
        return;
      }
      if (!gateAndArmHourlyCap('allow')) return;
      const btnLabel = cleanButtonLabel(allowBtn) || 'Allow';
      state.inFlight = true;
      try {
        clickedAllowButtons.set(allowBtn, Date.now());
        state.lastAllowAt = Date.now();
        state.allowCount += 1;
        recordHourlyAction();
        allowBtn.click();
        state.status = 'allowing';
        state.statusReason = `Allowed "${btnLabel}" (#${state.allowCount})`;
        addLog('allow', `Allowed "${btnLabel}" (#${state.allowCount})`, true);
      } finally {
        state.inFlight = false;
        render();
      }
    }

    function resolveActiveProjectName() {
      const gt = state.groundTruth;
      if (gt && gt.matchedProject) return String(gt.matchedProject).trim();
      const projs = gt && Array.isArray(gt.projects) ? gt.projects : [];
      if (projs.length === 1 && projs[0] && projs[0].name) return String(projs[0].name).trim();
      return '';
    }

    async function attachViaBridgeOrDom(req) {
      if (!hasBridgeTransport()) {
        return { ok: false, attached: 0, error: 'Extension or CDP bridge required for local file attachment.' };
      }
      const projName = String(req.project || resolveActiveProjectName() || '').trim();
      const paths = Array.isArray(req.paths) ? req.paths : [];
      const capturePaths = Array.isArray(req.capturePaths) ? req.capturePaths : [];
      const includeLatestStudioMedia = Boolean(req.includeLatestStudioMedia);

      // 1. Try native CDP DOM.setFileInputFiles first when CDP is active (zero base64 overhead, handles large videos/PDFs up to 64 MB)
      if (typeof window.__reboundCdpSend === 'function') {
      try {
        const composer = adapter.findComposer(document);
        const zone = (typeof adapter.findComposerZone === 'function' && adapter.findComposerZone(document))
          || (composer && composer.closest && composer.closest('input-container, .input-area-container, .input-area, .bottom-container, form, footer'))
          || (composer && composer.parentElement && composer.parentElement.parentElement)
          || document.body;
        // On React/Base UI Gemini Web, <input type="file"> and attachment trays can live in <form>'s immediate wrapper
        const observeRoot = (zone && zone.tagName === 'FORM' && zone.parentElement && zone.parentElement !== document.body)
          ? zone.parentElement
          : zone;
        let domMutated = false;
        const obs = observeRoot && typeof MutationObserver === 'function'
          ? new MutationObserver(muts => {
              if (muts.some(m => [...m.addedNodes].some(n => n && n.nodeType === 1))) domMutated = true;
            })
          : null;
        if (obs) obs.observe(observeRoot, { childList: true, subtree: true });
        try {
          const matchedPortForAttach = (state.groundTruth && Number(state.groundTruth.matchedPort || 0)) || 0;
          const cdpResp = await window.__reboundCdpSend({
            type: 'CDP_ATTACH_FILES',
            port: matchedPortForAttach,
            project: projName,
            paths,
            capturePaths,
            includeLatestStudioMedia,
          });
          if (cdpResp && cdpResp.ok && Number(cdpResp.attached || 0) > 0) {
            const waitEnd = Date.now() + 3000;
            while (Date.now() < waitEnd && !domMutated) {
              if (typeof adapter.hasComposerAttachment === 'function' && adapter.hasComposerAttachment(document)) {
                domMutated = true;
                break;
              }
              await bgSleep(80);
            }
            if (domMutated) {
              // Wait for Angular AND React/Base UI upload spinners and disabled Send state to settle before submitting
              const settleEnd = Date.now() + 18000;
              while (Date.now() < settleEnd) {
                const spinner = observeRoot && observeRoot.querySelector && observeRoot.querySelector(
                  'mat-progress-spinner, mat-progress-bar, [role="progressbar"], [aria-busy="true"], [class*="spinner" i], [class*="uploading" i]'
                );
                const attUploading = typeof adapter.inspectComposerAttachment === 'function' &&
                  Boolean((adapter.inspectComposerAttachment(document) || {}).source === 'upload_progress');
                const sendStillDisabled = typeof adapter.getComposerSendState === 'function' &&
                  adapter.getComposerSendState(document) === 'disabled';
                if ((!spinner || !isVisible(spinner)) && !attUploading && !sendStillDisabled) break;
                await bgSleep(180);
              }
              await bgSleep(250);
              return { ok: true, attached: Number(cdpResp.attached), via: 'cdp-native', warnings: cdpResp.warnings || [] };
            }
          }
        } finally {
          if (obs) obs.disconnect();
        }
      } catch {
        // fall through to DataTransfer paste/drop fallback
      }
      }

      // 2. Fallback (and primary path in Extension-only mode): read files via bridge and inject via paste / drag-and-drop
      const readResp = await sendToolBridgeMsg({
        type: 'READ_PROJECT_FILES_FOR_ATTACH',
        project: projName,
        paths,
        capturePaths,
        includeLatestStudioMedia,
      });
      if (!readResp || !readResp.ok || !Array.isArray(readResp.items) || !readResp.items.length) {
        return {
          ok: false,
          attached: 0,
          error: (readResp && readResp.error) || 'Failed to read files for attachment.',
        };
      }
      if (typeof adapter.attachFiles !== 'function') {
        return { ok: false, attached: 0, error: 'Site adapter does not support DOM file attachment.' };
      }
      if (req.stillWanted && !req.stillWanted()) return { ok: false, attached: 0, cancelled: true };
      const domRes = await adapter.attachFiles(document, readResp.items);
      if (domRes && domRes.attached > 0) {
        return { ok: true, attached: domRes.attached, via: domRes.via || 'dom', warnings: readResp.errors || [] };
      }
      return { ok: false, attached: 0, error: (domRes && domRes.error) || 'Failed to attach files to composer.' };
    }

    /** Sends the message that goes with files already attached: a refused send is retried alone, the files are not attached again. */
    async function submitAttachPrompt(p, flight) {
      if (!canStillAct(flight)) {
        pendingAttachSend = null;
        addLog('stop', `File(s) attached but not sent: ${whyCancelled(flight)}`, false);
        return;
      }
      recordAutoInjectedPrompt(p.basePrompt);
      const sendRes = await adapter.submitPrompt(document, p.basePrompt, {
        allowNonEmpty: true,
        allowStaleOnly: true,
        lastSubmittedPrompt: state.lastSubmittedPrompt,
        autoInjectedPrompts: state.autoInjectedPrompts,
        allowAttachments: true,
      });
      const sentOk = Boolean(sendRes && (sendRes === true || sendRes.ok)) || adapter.isGenerating(document);
      if (sentOk) {
        pendingAttachSend = null;
        recordHourlyAction();
        state.consecutiveSubmitFails = 0;
        state.lastSubmittedPrompt = p.basePrompt;
        state.composerDraftArmed = false;
        state.consecutiveCount += 1;
        state.consecutiveRetries = 0;
        state.allowCount = 0;
        state.lastActionAt = Date.now();
        if (p.cleanText) {
          state.previousTexts.push(p.cleanText);
          if (state.previousTexts.length > 6) state.previousTexts.shift();
          seenTurnKeys.add(p.turnKey);
        }
        lastProcessedEl = p.lastTurn;
        lastProcessedRaw = p.rawText;
        markTurnActed(p.lastTurn, p.turnCount, p.cleanText);
        state.status = 'sent';
        state.statusReason = `Attached ${p.attached} file(s) (${p.via})`;
        addLog('attach', `Attached ${p.attached} file(s) via ${p.via}: ${p.labels.join(', ')}`, true);
        return;
      }
      ignoreOwnStagedFiles();
      state.consecutiveSubmitFails = Number(state.consecutiveSubmitFails || 0) + 1;
      if (state.consecutiveSubmitFails < 3) {
        state.status = 'waiting';
        state.statusReason = `Transient attach-submit retry (${state.consecutiveSubmitFails}/2): ${(sendRes && sendRes.reason) || 'composer busy'}`;
        addLog('retry', state.statusReason, true);
        setTimeout(() => { if (state.enabled && !state.inFlight) evaluatePage().catch(() => {}); }, 2500);
      } else {
        stopNow((sendRes && sendRes.reason) || 'Attached files, but could not submit prompt', true);
      }
    }

    async function extractLatestTurnMedia(opts) {
      if (!hasBridgeTransport()) {
        return { ok: false, error: 'Extension or CDP bridge required to save extracted media.' };
      }
      const o = opts || {};
      const turns = adapter.findModelTurns(document);
      const targetTurn = o.turnEl || (turns.length ? turns[turns.length - 1] : null);
      if (!targetTurn) {
        return { ok: false, error: 'No model response turn found.' };
      }
      const items = await extractMediaFromTurnDom(targetTurn, {
        filenamePrefix: o.filenamePrefix || 'gemini-asset',
      });
      if (!items.length) {
        return { ok: false, error: 'No generated image, SVG, audio, or video found in the latest response.' };
      }
      const projName = String(o.project || resolveActiveProjectName() || '').trim();
      const outputDir = String(o.outputDir || 'gemini-media').trim() || 'gemini-media';
      const resp = await sendToolBridgeMsg({
        type: 'SAVE_GENERATED_MEDIA',
        project: projName,
        outputDir,
        items,
      });
      if (resp && resp.ok) {
        const savedList = Array.isArray(resp.saved)
          ? resp.saved.map(s => s && (s.path || s.filename)).filter(Boolean)
          : [];
        return {
          ok: true,
          count: Number(resp.count || savedList.length || items.length),
          project: resp.project || projName,
          outputDir: resp.outputDir || outputDir,
          savedPaths: savedList,
        };
      }
      return { ok: false, error: (resp && resp.error) || 'Failed to save generated media.' };
    }

    let actAfterSettleRunning = false;

    async function actAfterSettle() {
      if (!state.enabled || state.inFlight || actAfterSettleRunning) return;
      actAfterSettleRunning = true;
      try {
      if (!guardConversationScope()) return;
      if (typeof adapter.isLoginPage === 'function' && adapter.isLoginPage(document)) {
        state.status = 'waiting';
        state.statusReason = 'Sign in required';
        render();
        return;
      }
      if (adapter.isGenerating(document)) {
        const probeAct = buildLiveDomProbe();
        const genSigAct = `${probeAct.turnCount}:${probeAct.lastTurnLen}:${probeAct.lastTurnHash}:${probeAct.thoughtLen}:${probeAct.thoughtHash}`;
        if (probeAct.hasStopButton || !staleGeneratingSig || staleGeneratingSig !== genSigAct) {
          pendingSettleSig = '';
          state.status = 'generating';
          state.statusReason = probeAct.thoughtSummary ? `Thinking: ${probeAct.thoughtSummary}` : 'Model responding...';
          render();
          return;
        }
      }

      const turns = adapter.findModelTurns(document);
      const lastIdx = turns.length - 1;
      const lastTurn = lastIdx >= 0 ? turns[lastIdx] : null;
      const rawText = lastTurn ? (lastTurn.textContent || '') : '';
      const cleanText = lastTurn ? adapter.extractTurnText(lastTurn) : '';
      const turnKey = makeTurnKey(lastTurn, lastIdx, cleanText);
      const continueBtn = adapter.findContinueButton(document);
      const confirmBtn = typeof adapter.findConfirmButton === 'function' ? adapter.findConfirmButton(document) : null;
      const retryBtn = adapter.findRetryButton(document);
      const errorText = adapter.detectErrorText(document);
      const accountRisk = typeof adapter.detectAccountRisk === 'function' ? adapter.detectAccountRisk(document) : null;
      if (accountRisk && accountRisk.critical) {
        handleCriticalAccountRisk(accountRisk, turnKey);
        return;
      }
      const rateLimit = currentRateLimit();
      const settledSig = `${turnKey}:${Boolean(continueBtn)}:${Boolean(confirmBtn)}:${Boolean(retryBtn)}`;
      if (pendingSettleSig && settledSig !== pendingSettleSig) {
        // Content or controls changed during settleMs -> still streaming; wait another settle window.
        pendingSettleSig = settledSig;
        pendingSettleDueAt = Date.now() + state.settleMs;
        settleTimer = setTimeout(() => {
          settleTimer = null;
          pendingSettleDueAt = 0;
          actAfterSettle().catch(() => {});
        }, state.settleMs);
        return;
      }
      pendingSettleSig = '';
      pendingSettleDueAt = 0;

      if (lastActedTurnEl && !isSameActedTurn(lastTurn, turns.length, cleanText)) {
        clearActedTurn();
      }
      const hasThrottleRecoveryNow = Boolean(waitedThrottleKey && (waitedThrottleKey === turnKey || waitedThrottleKey === '__throttled__'));
      if (
        isSameActedTurn(lastTurn, turns.length, cleanText) &&
        !continueBtn &&
        !confirmBtn &&
        !retryBtn &&
        !errorText &&
        !rateLimit &&
        !hasThrottleRecoveryNow
      ) {
        if (cleanText) seenTurnKeys.add(turnKey);
        lastProcessedEl = lastTurn;
        lastProcessedRaw = rawText;
        state.status = 'awaiting_response';
        state.statusReason = 'Waiting for model response...';
        render();
        return;
      }

      const flight = takeFlight();
      const pendingSend = pendingToolReply || pendingAttachSend;
      if (pendingSend) {
        // The answer may have grown since (the user clicked "Continue"): what already ran must not run again.
        const hasGrown = lastTurn === pendingSend.lastTurn && cleanText !== pendingSend.cleanText && cleanText.startsWith(pendingSend.cleanText);
        if (hasGrown || pendingSend.signature === toolTurnSignature(lastTurn, cleanText)) {
          pendingSend.turnKey = turnKey;
          seenToolTurnKeys.add(turnKey);
          state.inFlight = true;
          try {
            await (pendingToolReply ? submitToolReply(pendingToolReply, flight) : submitAttachPrompt(pendingAttachSend, flight));
          } finally {
            state.inFlight = false;
            render();
          }
          return;
        }
        // The chat moved on without it.
        pendingToolReply = null;
        pendingAttachSend = null;
      }

      // Tool-bridge execution for sites without native MCP connectors (e.g. DeepSeek / Qwen <rebound_call>).
      if (
        adapter.supportsToolBridge &&
        typeof window !== 'undefined' &&
        window.ReboundProtocol &&
        typeof window.ReboundProtocol.extractToolCalls === 'function' &&
        !seenToolTurnKeys.has(turnKey)
      ) {
        const P = window.ReboundProtocol;
        const isLocalOnlyMode = state.toolBridgeMode === 'local_only';
        const askedKey = [turnKey, state.toolBridgeMode, state.safeMode, state.toolBridgeAllowWebWrites, typeof adapter.detectWebToolsActive === 'function' && Boolean(adapter.detectWebToolsActive(document))].join('|');
        if (state.pendingToolCalls && state.pendingToolCalls.askedKey === askedKey) {
          // Already asked for this very call: keep waiting quietly.
          state.status = 'done';
          state.statusReason = state.pendingToolCalls.askedReason;
          render();
          return;
        }
        let toolCalls = cleanText ? P.extractToolCalls(cleanText) : [];
        let recoveredFromThought = false;
        let thoughtRequiresApproval = false;
        if (
          toolCalls.length === 0 &&
          CA &&
          typeof CA.recoverCallsFromThought === 'function' &&
          typeof adapter.extractThoughtText === 'function' &&
          lastTurn
        ) {
          const thoughtText = adapter.extractThoughtText(lastTurn, document);
          if (thoughtText) {
            const rec = CA.recoverCallsFromThought(cleanText, thoughtText, P, { allowTerminalReply: isLocalOnlyMode });
            if (rec && rec.recovered && Array.isArray(rec.calls) && rec.calls.length > 0) {
              toolCalls = rec.calls;
              recoveredFromThought = true;
              thoughtRequiresApproval = Boolean(rec.requiresApproval || isLocalOnlyMode);
              addLog(
                'info',
                isLocalOnlyMode
                  ? `Extracted ${toolCalls.length} call(s) from DeepThink for 1-click local apply (0 reply)`
                  : (thoughtRequiresApproval
                    ? `Recovered ${toolCalls.length} write call(s) from thought — approval required`
                    : `Recovered ${toolCalls.length} read-only call(s) from thought`),
                true
              );
            }
          }
        }
        if (toolCalls.length > 0) {
          const webToolsActive = Boolean(typeof adapter.detectWebToolsActive === 'function' && adapter.detectWebToolsActive(document));
          const rawMode = state.toolBridgeMode || 'full_auto';
          const allowWebWrites = Boolean(state.toolBridgeAllowWebWrites);
          const effectiveWebGuard = webToolsActive && !(allowWebWrites && rawMode === 'full_auto');
          const effectiveMode = state.safeMode ? 'manual' : ((effectiveWebGuard && rawMode !== 'manual') ? 'read_auto' : rawMode);
          const resolvedMode = rawMode === 'local_only' ? 'local_only' : effectiveMode;
          const hasWrite = toolCalls.some(c => c.valid && typeof P.isWriteTool === 'function' && P.isWriteTool(c.tool));
          if (resolvedMode === 'local_only' || thoughtRequiresApproval || resolvedMode === 'manual' || (resolvedMode === 'read_auto' && hasWrite)) {
            state.pendingToolCalls = {
              turnKey,
              calls: toolCalls,
              lastTurn,
              rawText,
              webToolsActive,
              effectiveMode: resolvedMode,
              fromThought: recoveredFromThought,
              url: location.href,
            };
            state.status = 'done';
            state.statusReason = resolvedMode === 'local_only'
              ? `Local 1-Shot ready${recoveredFromThought ? ' (from thought)' : ''} — click Apply Locally (0 reply)`
              : (recoveredFromThought
                ? 'MCP approval needed (recovered from thought)'
                : (effectiveWebGuard && rawMode !== 'read_auto'
                  ? 'MCP approval needed (web search active)'
                  : 'MCP approval needed: tool call'));
            Object.assign(state.pendingToolCalls, { askedKey, askedReason: state.statusReason });
            state.drawerOpen = true;
            addLog('ask', state.statusReason, true);
            notifyAgentAskIfNeeded('approval', turnKey, `${toolCalls.length} tool call(s) ready${resolvedMode === 'local_only' ? ' (Apply Locally, 0 reply)' : (recoveredFromThought ? ' (from thought)' : '')}`);
            runChatDomEnhancement();
            render();
            return;
          }
          state.inFlight = true;
          try {
            await runToolBridgeCalls(toolCalls, turnKey, lastTurn, rawText, webToolsActive, false, recoveredFromThought, false);
          } finally {
            state.inFlight = false;
            render();
          }
          return;
        }
        if (isLocalOnlyMode) {
          // Local 1-Shot mode never sends automated continuation messages back to the chat.
          lastProcessedEl = lastTurn;
          lastProcessedRaw = rawText;
          if (cleanText) seenTurnKeys.add(turnKey);
          state.status = 'done';
          state.statusReason = 'Local 1-Shot complete (0 auto-reply sent)';
          render();
          return;
        }
      }

      const groundTruth = await fetchGroundTruth(cleanText);
      if (!state.enabled || !guardConversationScope()) return;
      const gtRunning = Boolean(
        groundTruth &&
        Number(groundTruth.connectedServers || 0) > 0 &&
        (Number(groundTruth.runningJobs || 0) > 0 || Number(groundTruth.activeCalls || 0) > 0)
      );
      if (gtRunning) {
        if (!state.mcpBusySince) state.mcpBusySince = Date.now();
      } else {
        state.mcpBusySince = 0;
      }
      const inPostSubmitGraceSettle = Boolean(state.lastUserSubmitAt && (Date.now() - state.lastUserSubmitAt < 2200));
      const draftSettle = inspectLiveDraft(inPostSubmitGraceSettle);
      const hasUserAttachment = Boolean(draftSettle.hasDraft && draftSettle.hasAttachment);
      const hasUserDraft = Boolean(draftSettle.hasDraft && (draftSettle.hasText || draftSettle.isDictating));
      const isDictating = Boolean(draftSettle.isDictating);
      if (!draftSettle.hasDraft) {
        state.composerDraftArmed = false;
        state.lastDraftInfo = null;
      } else {
        state.lastDraftInfo = draftSettle;
      }
      const isTypingDraft = Boolean(hasUserDraft && draftSettle.isTyping);

      if (geminiAcct && (state.justEnabled || state.rateLimitJustCleared || (Date.now() - Number(state.geminiUsage.updatedAtMs || 0) > 8000))) {
        await Promise.race([pollGeminiUsage(Boolean(state.justEnabled || state.rateLimitJustCleared)), bgSleep(1500)]).catch(() => {});
        if (!canStillAct(flight)) return;
      }
      const usageQuota = getLiveUsageQuotaSnapshot(document);
      const modelDowngrade = typeof adapter.detectModelDowngrade === 'function' ? adapter.detectModelDowngrade(document) : null;
      const chatTitleNow = typeof adapter.detectConversationTitle === 'function' ? adapter.detectConversationTitle(document) : '';
      const connectorHintsNow = typeof adapter.detectConnectorHints === 'function' ? adapter.detectConnectorHints(document) : '';
      const userTurnsNow = typeof adapter.findUserTurns === 'function' ? adapter.findUserTurns(document) : [];
      const initialUserPromptNow = userTurnsNow.length ? String(userTurnsNow[0].innerText || userTurnsNow[0].textContent || '').trim().slice(0, 1200) : '';
      let previousSubstantiveReplyNow = '';
      for (let ti = turns.length - 2; ti >= 0; ti -= 1) {
        const candidatePrev = String(adapter.extractTurnText(turns[ti]) || '').trim();
        if (candidatePrev && !isContextAmnesiaReply(candidatePrev)) {
          previousSubstantiveReplyNow = candidatePrev;
          break;
        }
      }
      if (!previousSubstantiveReplyNow && Array.isArray(state.previousTexts)) {
        for (let pi = state.previousTexts.length - 1; pi >= 0; pi -= 1) {
          const candidatePrev = String(state.previousTexts[pi] || '').trim();
          if (candidatePrev && !isContextAmnesiaReply(candidatePrev)) {
            previousSubstantiveReplyNow = candidatePrev;
            break;
          }
        }
      }
      const userSigNow = buildLiveDomProbe().userSig;
      const limitedNow = Boolean(rateLimit && rateLimit.limited && !rateLimit.isFrequencyThrottle);
      const lostToLimit = limitedNow ? lastMessageUnanswered() : Boolean(limitLostUserSig && limitLostUserSig === userSigNow);
      const closingUnanswered = Boolean(state.sessionWrapUpSent && !state.safeMode && (lastMessageUnanswered() || isRetryableErrorText(errorText)));
      const answerWillNotCome = lostToLimit || (closingUnanswered && Boolean(stalePendingUserSig) && stalePendingUserSig === userSigNow);
      const snapshot = {
        isGenerating: false,
        pendingUserTurn: !answerWillNotCome && waitingForAnswer(),
        hasUserAttachment,
        hasUserDraft,
        isTypingDraft,
        isDictating,
        hasContinueButton: Boolean(continueBtn),
        hasConfirmButton: Boolean(confirmBtn),
        hasRetryButton: Boolean(retryBtn),
        errorText,
        accountRisk,
        rateLimit,
        modelDowngrade,
        usageQuota,
        contextPct: usageQuota ? usageQuota.pct : 0,
        chatTitle: chatTitleNow,
        connectorHints: connectorHintsNow,
        initialUserPrompt: initialUserPromptNow,
        previousSubstantiveReply: previousSubstantiveReplyNow,
        turnCount: turns.length,
        lastTurnText: cleanText,
        groundTruth,
      };
      const decision = classifyTurnState(snapshot, {
        // Our last message got no answer: the last one is the one already read, not a repetition.
        previousTexts: closingUnanswered || lostToLimit ? [] : state.previousTexts,
        consecutiveCount: state.consecutiveCount,
        consecutiveRetries: state.consecutiveRetries,
        amnesiaRecoveryCount: Number(state.amnesiaRecoveryCount || 0),
        hasPriorContext: Boolean(turns.length >= 2 || previousSubstantiveReplyNow || initialUserPromptNow),
        maxConsecutive: state.maxConsecutive,
        maxRetries: state.maxRetries,
        continueMode: state.continueMode,
        autoAttach: state.autoAttach,
        autoExtract: state.autoExtract,
        alreadyAttachedTurn: attachedTurnKeys.has(turnKey),
        alreadyExtractedTurn: extractedTurnKeys.has(turnKey),
        consumedAttachmentIds,
        minDelaySec: state.minDelaySec,
        adaptiveMinGapSec: state.adaptiveMinGapSec,
        freqThrottleStreak: state.freqThrottleStreak,
        freqThrottleCooldownElapsed: hasThrottleRecoveryNow,
        asyncWaitDefaultSec: state.asyncWaitDefaultSec,
        maxAsyncWaitSec: state.maxAsyncWaitSec,
        asyncWaitStreak: state.asyncWaitStreak,
        backoffEnabled: state.backoffEnabled,
        autoWrapUpEnabled: state.autoWrapUpEnabled !== false,
        autoWrapUpPct: state.autoWrapUpPct,
        sessionWrapUpSent: state.sessionWrapUpSent,
        justEnabled: Boolean(state.justEnabled),
        rateLimitCleared: Boolean(state.rateLimitJustCleared),
        mcpBusyElapsedMs: state.mcpBusySince ? (Date.now() - state.mcpBusySince) : 0,
        sessionActivitySinceMs: state.sessionActivitySinceMs,
      });

      let effectiveDecision = closingBeforeStop(decision, {
        autoWrapUpEnabled: state.autoWrapUpEnabled,
        sessionWrapUpSent: state.sessionWrapUpSent,
        closingUnanswered: closingUnanswered && state.consecutiveRetries < state.maxRetries,
        closingDue: state.closingDue,
        limited: limitedNow,
      });
      if (effectiveDecision.needsFreeModel && !state.safeMode && typeof adapter.takeFreeModel === 'function' && Date.now() >= state.freeModelSearchedUntil) {
        state.freeModelSearchedUntil = Number(effectiveDecision.resetAtMs || 0) || (Date.now() + 1800000);
        state.status = 'waiting';
        state.statusReason = 'Limit reached: looking for a model that can write the closing...';
        render();
        const change = await adapter.takeFreeModel(document);
        if (change.ok) state.modelChange = change;
        if (!canStillAct(flight)) { giveModelBack(); return; }
        if (change.ok) {
          state.closingDue = 'limit_reached';
          addLog('info', `Limit reached: closing written by ${change.to.label}, then ${change.from.label} is put back`, true);
          effectiveDecision = { state: 'needs_wrap_up', action: 'send_prompt', reason: 'closing_at_limit', isWrapUp: true, closingReason: 'limit_reached' };
        } else {
          addLog('info', 'Limit reached and no free model can answer: waiting for the reset, then the work goes on', false);
        }
      }
      if (effectiveDecision.needsFreeModel && state.modelChange && state.modelChange.unsure && closingUnanswered) {
        // That model was limited too: the closing was lost, the work goes on after the reset.
        addLog('info', `${state.modelChange.to.label} did not answer either: waiting for the reset, then the work goes on`, false);
        state.sessionWrapUpSent = false;
        state.closingDue = '';
        giveModelBack();
      }
      if (effectiveDecision.action !== 'wait' || effectiveDecision.reason === 'no_turn_text') {
        state.justEnabled = false;
        state.rateLimitJustCleared = false;
      }

      if (effectiveDecision.action === 'wait') {
        state.status = effectiveDecision.state === 'mcp_busy'
          ? 'mcp_busy'
          : effectiveDecision.state === 'composer_attachment'
            ? 'composer_attachment'
            : effectiveDecision.state === 'composer_draft'
              ? 'composer_draft'
              : effectiveDecision.state === 'awaiting_response'
                ? 'awaiting_response'
                : 'watching';
        state.statusReason = effectiveDecision.state === 'composer_attachment'
          ? (formatDraftReason(draftSettle) || 'Waiting: unsent attachment in composer')
          : effectiveDecision.state === 'composer_draft'
            ? (formatDraftReason(draftSettle) || (effectiveDecision.reason === 'user_typing_draft' ? 'Waiting: typing draft in composer' : 'Waiting: unsent draft in composer'))
            : effectiveDecision.state === 'awaiting_response'
              ? 'Waiting for model response...'
              : effectiveDecision.reason;
        render();
        return;
      }

      if (effectiveDecision.action === 'wait_rate_limit') {
        const isFreq = Boolean(effectiveDecision.isFrequencyThrottle);
        const rlDelaySec = Math.max(15, Number(effectiveDecision.delaySec || 0));
        clearDelayState();
        if (lostToLimit) {
          limitLostUserSig = userSigNow;
          clearActedTurn(); // once the limit is over, the last answer is where the work goes on from
        }
        if (isFreq) {
          state.freqThrottleStreak = Number(state.freqThrottleStreak || 0) + 1;
          state.healthyTurnsSinceThrottle = 0;
          const gapLadder = [14, 20, 30, 45];
          const nextGap = gapLadder[Math.min(state.freqThrottleStreak - 1, gapLadder.length - 1)];
          state.adaptiveMinGapSec = Math.max(Number(state.adaptiveMinGapSec || 0), nextGap);
          const riskEval = reportAccountGuardRisk('frequency_throttle', effectiveDecision.reason || 'frequency_throttle', 0, (rateLimit && rateLimit.rawText) || errorText || '');
          // Escalate conservatively to Safe mode (human click) on the 2nd anti-flood warning within 30 minutes.
          if (riskEval && riskEval.escalateSafeMode && !state.safeMode) {
            state.safeMode = true;
            try { localStorage.setItem(`rebound_ac_safe_mode_v1:${adapter.id}`, '1'); } catch { /* ignore */ }
            const escMsg = 'Account Shield: 2nd anti-flood warning in 30m — switched to Safe mode (human click) to protect account';
            addLog('ask', escMsg, false);
            notifyAgentAskIfNeeded('safe_escalation', `safe_esc:${turnKey}:${state.freqThrottleStreak}`, escMsg);
            stopNow(escMsg, true);
            state.drawerOpen = true;
            render();
            return;
          }
        }
        state.delayTotalSec = rlDelaySec;
        state.delayUntil = Date.now() + rlDelaySec * 1000;
        state.delayReason = effectiveDecision.reason || 'rate_limit';
        state.delayTurnKey = turnKey;
        state.delayIsAsyncWait = false;
        state.delayIsRateLimit = true;
        state.delayIsFrequencyThrottle = isFreq;
        state.delayResetLabel = String(effectiveDecision.resetLabel || '');
        state.status = 'cooldown';
        state.statusReason = state.delayResetLabel
          ? `Rate limit · resets at ${state.delayResetLabel} (${formatCountdownCompact(rlDelaySec)} left)`
          : isFreq
            ? `Anti-flood cooldown · waiting ${formatCountdownCompact(rlDelaySec)} (next min gap ${state.adaptiveMinGapSec}s)`
            : `Rate limit · waiting ${formatCountdownCompact(rlDelaySec)}`;
        addLog('wait', state.statusReason, true);
        delayTimer = setTimeout(() => {
          delayTimer = null;
          if (!state.enabled || state.inFlight) return;
          evaluatePage().catch(() => {});
        }, Math.min(rlDelaySec * 1000 + 80, 2147483000));
        render();
        return;
      }
      if (!effectiveDecision.isThrottleRecovery && (state.freqThrottleStreak > 0 || state.adaptiveMinGapSec > 0) && effectiveDecision.action !== 'wait') {
        state.freqThrottleStreak = 0;
        waitedThrottleKey = '';
        state.healthyTurnsSinceThrottle = Number(state.healthyTurnsSinceThrottle || 0) + 1;
        if (state.healthyTurnsSinceThrottle >= 8 && state.adaptiveMinGapSec > 0) {
          state.adaptiveMinGapSec = Math.max(0, state.adaptiveMinGapSec - 4);
          state.healthyTurnsSinceThrottle = 0;
        }
      }

      // Smart pre-continue delay / random jitter / Account Shield natural pacing / async-process wait countdown
      const isActionableTurn = (
        effectiveDecision.action === 'send_prompt' ||
        effectiveDecision.action === 'click_continue' ||
        effectiveDecision.action === 'click_confirm' ||
        effectiveDecision.action === 'click_retry' ||
        effectiveDecision.action === 'send_retry' ||
        effectiveDecision.action === 'attach_and_send'
      );
      const shieldPolicyNow = getAccountShieldPolicy(adapter.id, state.shieldProfile);
      let shieldMinGapRem = 0;
      if (isActionableTurn && !effectiveDecision.isWrapUp && shieldPolicyNow.minGapSec > 0) {
        const refLast = Math.max(Number(state.lastActionAt || 0), Number((state.accountGuard && state.accountGuard.lastActionMs) || 0));
        if (refLast > 0) {
          const elSec = (Date.now() - refLast) / 1000;
          if (elSec < shieldPolicyNow.minGapSec) {
            shieldMinGapRem = Math.ceil(shieldPolicyNow.minGapSec - elSec);
          }
        }
      }
      const jitterAddSec = (isActionableTurn && !effectiveDecision.isWrapUp)
        ? (Number(state.jitterMaxSec || 0) > 0
          ? computeSafeJitterSec(state.jitterMaxSec)
          : (shieldPolicyNow.jitterMaxSec > 0 ? computeBellJitterSec(shieldPolicyNow.jitterMinSec, shieldPolicyNow.jitterMaxSec) : 0))
        : 0;
      const neededDelaySec = Math.max(Number(effectiveDecision.delaySec || 0), shieldMinGapRem) + jitterAddSec;
      if (neededDelaySec > 0 && waitedTurnKey !== turnKey && isActionableTurn) {
        clearDelayState();
        state.delayTotalSec = neededDelaySec;
        state.delayUntil = Date.now() + neededDelaySec * 1000;
        const baseReason = effectiveDecision.delayReason || '';
        state.delayReason = baseReason && jitterAddSec > 0
          ? `${baseReason} + ${jitterAddSec}s jitter`
          : (baseReason || `${jitterAddSec}s jitter`);
        state.delayTurnKey = turnKey;
        state.delayIsAsyncWait = Boolean(effectiveDecision.isAsyncWait);
        state.status = 'cooldown';
        state.statusReason = `Waiting ${neededDelaySec}s / ${neededDelaySec}s (${state.delayReason})`;
        addLog('wait', `Waiting ${neededDelaySec}s before continuing (${state.delayReason})`, true);
        delayTimer = setTimeout(() => {
          delayTimer = null;
          if (!state.enabled || state.inFlight) return;
          evaluatePage().catch(() => {});
        }, neededDelaySec * 1000 + 80);
        render();
        return;
      }
      if (!effectiveDecision.isAsyncWait) {
        state.asyncWaitStreak = 0;
      }
      if (isActionableTurn && !effectiveDecision.isWrapUp && !gateAndArmHourlyCap(turnKey)) {
        return;
      }

      if (effectiveDecision.action === 'stop') {
        state.composerDraftArmed = false;
        lastProcessedEl = lastTurn;
        lastProcessedRaw = rawText;
        if (cleanText) seenTurnKeys.add(turnKey);
        if (effectiveDecision.state === 'account_risk') {
          handleCriticalAccountRisk({
            critical: true,
            kind: effectiveDecision.riskKind || 'account_suspended',
            reason: effectiveDecision.reason,
            lockedUntilMs: effectiveDecision.lockedUntilMs,
            rawText: effectiveDecision.rawText,
          }, turnKey);
          return;
        }
        if (effectiveDecision.state === 'user_stopped') {
          pauseAfterManualStop('Paused: response stopped by user (send a message to resume)');
          return;
        }
        if (effectiveDecision.state === 'wrap_up_done') {
          stopNow('Auto-stopped: session wrap-up completed (anti-degradation)', false);
          return;
        }
        if (effectiveDecision.state === 'quota_exhausted') {
          stopNow(`Auto-stopped before model degradation: ${effectiveDecision.reason}`, true);
          return;
        }
        if (effectiveDecision.state === 'model_downgraded') {
          stopNow(`Auto-stopped: ${effectiveDecision.reason}`, true);
          return;
        }
        if (effectiveDecision.state === 'done') {
          state.status = 'done';
          state.statusReason = effectiveDecision.reason === 'explicit_completion'
            ? 'Task marked complete'
            : effectiveDecision.reason === 'mcp_plan_complete'
              ? 'All plan steps completed'
              : effectiveDecision.reason === 'mcp_access_pending'
                ? (effectiveDecision.detail ? `MCP approval needed: ${effectiveDecision.detail}` : 'MCP approval needed in rebound-mcp')
                : effectiveDecision.reason === 'mcp_plan_blocked'
                  ? 'Remaining plan steps are blocked'
                  : effectiveDecision.reason === 'needs_user_input'
                    ? 'Waiting for your answer / choice'
                    : 'Turn complete (no continue cue / button)';
          if (effectiveDecision.reason === 'explicit_completion' || effectiveDecision.reason === 'mcp_plan_complete') {
            state.consecutiveCount = 0;
          }
          state.consecutiveRetries = 0;
          addLog('done', state.statusReason, true);
          giveModelBack();
          if (effectiveDecision.reason === 'needs_user_input') {
            notifyAgentAskIfNeeded('ask', turnKey, cleanText);
          }
          render();
          return;
        }
        stopNow(`Auto-stopped: ${effectiveDecision.reason}`, true);
        return;
      }

      // Final live draft guard before any automated submit (never merge/overwrite user draft staged during settle).
      if (
        effectiveDecision.action === 'send_prompt' ||
        effectiveDecision.action === 'send_retry' ||
        effectiveDecision.action === 'attach_and_send' ||
        effectiveDecision.action === 'extract_media'
      ) {
        const draftFinal = inspectLiveDraft(Boolean(state.lastUserSubmitAt && (Date.now() - state.lastUserSubmitAt < 2200)));
        if (draftFinal.hasDraft) {
          state.lastDraftInfo = draftFinal;
          state.status = draftFinal.kind === 'attachment' ? 'composer_attachment' : 'composer_draft';
          state.statusReason = formatDraftReason(draftFinal);
          render();
          return;
        }
      }

      // Mode Safe semi-automatique (Natif): prefill drafts without sending, highlight native button, pause & notify.
      if (state.safeMode) {
        const safePlan = resolveSafeModeAction(effectiveDecision);
        if (safePlan) {
          if (safePlan.kind === 'highlight_button') {
            const targetBtn = safePlan.buttonKind === 'continue'
              ? continueBtn
              : safePlan.buttonKind === 'confirm'
                ? confirmBtn
                : (safePlan.buttonKind === 'retry' && (isRetryableErrorText(errorText) || effectiveDecision.isThrottleRecovery) ? retryBtn : null);
            if (!targetBtn) {
              return;
            }
            const btnLabel = cleanButtonLabel(targetBtn) || safePlan.buttonKind;
            const sKey = `safe:${safePlan.buttonKind}:${turnKey}`;
            highlightSafeButton(targetBtn);
            state.safePending = {
              kind: 'highlight_button',
              buttonKind: safePlan.buttonKind,
              action: effectiveDecision.action,
              turnKey,
              reason: safePlan.reason,
              prompt: '',
              buttonLabel: btnLabel,
              createdAt: Date.now(),
            };
            state.status = 'safe_pending';
            state.statusReason = `Safe mode: click "${btnLabel}"`;
            addLog('ask', state.statusReason, true);
            notifyAgentAskIfNeeded(`safe_${safePlan.buttonKind}`, sKey, `Safe mode paused: click "${btnLabel}" on the page.`);
            render();
            return;
          }
          if (safePlan.kind === 'pause_only') {
            const sKey = `safe:attach:${turnKey}`;
            state.safePending = {
              kind: 'pause_only',
              buttonKind: 'attach',
              action: effectiveDecision.action,
              turnKey,
              reason: safePlan.reason,
              prompt: '',
              buttonLabel: 'Attach',
              createdAt: Date.now(),
            };
            state.status = 'safe_pending';
            state.statusReason = 'Safe mode: review pending file attachment';
            addLog('ask', state.statusReason, true);
            notifyAgentAskIfNeeded('safe_attach', sKey, 'Safe mode paused: pending file attachment awaits manual review.');
            render();
            return;
          }
          if (safePlan.kind === 'prefill_draft') {
            const comp = adapter.findComposer(document);
            if (!comp) {
              state.status = 'waiting';
              state.statusReason = 'Safe mode: composer not found';
              render();
              return;
            }
            const nextNum = state.consecutiveCount + 1;
            const basePrompt = buildContinuationPrompt(
              snapshot,
              Object.assign({}, state, { isContextRecovery: Boolean(effectiveDecision.isContextRecovery) }),
              nextNum
            );
            const insRes = insertDraftIntoComposer(comp, basePrompt, { doc: document, win: window });
            if (!insRes || !insRes.ok) {
              state.status = 'waiting';
              state.statusReason = `Safe mode: could not prefill draft (${(insRes && insRes.reason) || 'unknown'})`;
              render();
              return;
            }
            recordAutoInjectedPrompt(basePrompt);
            const sendBtn = typeof adapter.findSendButton === 'function' ? adapter.findSendButton(document) : null;
            if (sendBtn) {
              highlightSafeButton(sendBtn);
            } else {
              if (safeHighlightTimer) clearTimeout(safeHighlightTimer);
              safeHighlightTimer = setTimeout(() => {
                safeHighlightTimer = null;
                if (!state.safePending || state.safePending.buttonKind !== 'send') return;
                const lateBtn = typeof adapter.findSendButton === 'function' ? adapter.findSendButton(document) : null;
                if (lateBtn) {
                  highlightSafeButton(lateBtn);
                  state.safePending.buttonLabel = cleanButtonLabel(lateBtn) || 'Send';
                  state.statusReason = `Safe mode: draft ready — click "${state.safePending.buttonLabel}"`;
                  render();
                }
              }, 160);
            }
            const sKey = `safe:send:${turnKey}`;
            const sendLabel = sendBtn ? (cleanButtonLabel(sendBtn) || 'Send') : 'Send';
            state.safePending = {
              kind: 'prefill_draft',
              buttonKind: 'send',
              action: effectiveDecision.action,
              turnKey,
              reason: safePlan.reason,
              prompt: basePrompt,
              isWrapUp: Boolean(effectiveDecision.isWrapUp || resolveEffectiveUsageQuota(snapshot, state, nextNum).triggered),
              buttonLabel: sendLabel,
              createdAt: Date.now(),
            };
            state.status = 'safe_pending';
            state.statusReason = sendBtn
              ? `Safe mode: draft ready — click "${sendLabel}"`
              : 'Safe mode: draft ready — review & send';
            addLog('ask', state.statusReason, true);
            notifyAgentAskIfNeeded('safe_send', sKey, basePrompt.slice(0, 180));
            render();
            return;
          }
        }
      }

      state.inFlight = true;
      try {
        if (effectiveDecision.action === 'extract_media') {
          extractedTurnKeys.add(turnKey);
          state.status = 'extracting';
          state.statusReason = 'Extracting generated media...';
          render();
          const exDir = effectiveDecision.extractDir || { outputDir: 'gemini-media', filenamePrefix: 'gemini-asset' };
          const exRes = await extractLatestTurnMedia({
            turnEl: lastTurn,
            outputDir: exDir.outputDir,
            filenamePrefix: exDir.filenamePrefix,
          });
          if (exRes && exRes.ok) {
            addLog('extract', `Saved ${exRes.count} media -> ${exRes.outputDir}`, true);
            if (effectiveDecision.doneAfter) {
              lastProcessedEl = lastTurn;
              lastProcessedRaw = rawText;
              if (cleanText) seenTurnKeys.add(turnKey);
              state.status = 'done';
              state.statusReason = `Saved ${exRes.count} media -> ${exRes.outputDir}`;
              state.consecutiveCount = 0;
              state.consecutiveRetries = 0;
              return;
            }
            const isFr = /\b(etape|suite|termine|fichier|image|enregistre|dossier|genere)\b/i.test(
              cleanText.normalize ? cleanText.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : cleanText
            );
            if (!canStillAct(flight)) {
              addLog('stop', `Media saved, follow-up not sent: ${whyCancelled(flight)}`, false);
              return;
            }
            const follow = buildExtractionFollowUpPrompt(exRes.savedPaths, { isFrench: isFr });
            recordAutoInjectedPrompt(follow);
            const sendRes = await adapter.submitPrompt(document, follow, {
              allowNonEmpty: true,
              allowStaleOnly: true,
              lastSubmittedPrompt: state.lastSubmittedPrompt,
              autoInjectedPrompts: state.autoInjectedPrompts,
            });
            const sentOk = Boolean(sendRes && (sendRes === true || sendRes.ok));
            if (sentOk) {
              state.lastSubmittedPrompt = follow;
              state.composerDraftArmed = false;
              state.consecutiveCount += 1;
              state.consecutiveRetries = 0;
              state.allowCount = 0;
              state.lastActionAt = Date.now();
              if (cleanText) {
                state.previousTexts.push(cleanText);
                if (state.previousTexts.length > 6) state.previousTexts.shift();
                seenTurnKeys.add(turnKey);
              }
              lastProcessedEl = lastTurn;
              lastProcessedRaw = rawText;
              markTurnActed(lastTurn, turns.length, cleanText);
              state.status = 'sent';
              state.statusReason = `Extracted ${exRes.count} media & continued`;
            }
          } else {
            addLog('extract', (exRes && exRes.error) || 'Media extraction failed', false);
            if (effectiveDecision.doneAfter) {
              lastProcessedEl = lastTurn;
              lastProcessedRaw = rawText;
              if (cleanText) seenTurnKeys.add(turnKey);
              state.status = 'done';
              state.statusReason = 'Turn complete (no media extracted)';
            }
          }
          return;
        }
        if (effectiveDecision.action === 'attach_and_send') {
          let attIds = Array.isArray(effectiveDecision.attachmentIds) ? effectiveDecision.attachmentIds.slice() : [];
          let attachPaths = Array.isArray(effectiveDecision.attachPaths) ? effectiveDecision.attachPaths.slice() : [];
          let capturePaths = Array.isArray(effectiveDecision.capturePaths) ? effectiveDecision.capturePaths.slice() : [];
          let attachLabels = Array.isArray(effectiveDecision.attachLabels) ? effectiveDecision.attachLabels.slice() : [];
          const hasProtocolAttach = effectiveDecision.reason === 'protocol_attach';
          const matchedPort = groundTruth && groundTruth.matchedPort ? groundTruth.matchedPort : 0;
          const matchedSid = groundTruth && groundTruth.matchedSessionId ? String(groundTruth.matchedSessionId) : '';
          const activeProj = resolveActiveProjectName();

          // Atomic server-side claim BEFORE uploading so concurrent tabs/browsers can never steal or double-attach the same queue items.
          if (attIds.length > 0 && hasBridgeTransport()) {
            try {
              const claimResp = await sendToolBridgeMsg({
                type: 'CLAIM_PENDING_ATTACHMENTS',
                port: matchedPort,
                project: activeProj,
                ids: attIds,
                sessionId: matchedSid,
                leaseSec: 90,
              });
              if (claimResp && claimResp.ok && Array.isArray(claimResp.claimedIds)) {
                const grantedSet = new Set(claimResp.claimedIds.map(Number));
                if (grantedSet.size === 0 && !hasProtocolAttach) {
                  for (const id of attIds) consumedAttachmentIds.add(id);
                  addLog('attach', 'Skipped pending attachment(s) already claimed by another tab/session', true);
                  state.status = 'watching';
                  state.statusReason = 'Attachment handled by owner tab';
                  render();
                  return;
                }
                attIds = attIds.filter(id => grantedSet.has(Number(id)));
                if (Array.isArray(claimResp.claimed) && !hasProtocolAttach) {
                  attachPaths = [];
                  capturePaths = [];
                  attachLabels = [];
                  for (const item of claimResp.claimed) {
                    if (!item || !item.path) continue;
                    if (item.kind === 'capture') capturePaths.push(String(item.path));
                    else attachPaths.push(String(item.path));
                    attachLabels.push(String(item.path));
                  }
                }
              }
            } catch {
              // Older server without /api/attachments/claim: continue with local guards
            }
          }

          const releaseClaim = () => {
            if (!attIds.length || !hasBridgeTransport()) return;
            sendToolBridgeMsg({ type: 'RELEASE_PENDING_ATTACHMENTS', port: matchedPort, project: activeProj, ids: attIds }).catch(() => {});
          };
          if (!canStillAct(flight)) {
            releaseClaim();
            addLog('stop', `File(s) not attached: ${whyCancelled(flight)}`, false);
            return;
          }
          state.status = 'attaching';
          state.statusReason = `Attaching ${attachLabels.length || 1} file(s)...`;
          render();
          const attRes = await attachViaBridgeOrDom({
            stillWanted: () => canStillAct(flight),
            project: activeProj,
            paths: attachPaths,
            capturePaths,
            includeLatestStudioMedia: Boolean(effectiveDecision.includeLatestStudioMedia),
          });
          if (attRes && attRes.ok && attRes.attached > 0) {
            attachedTurnKeys.add(turnKey);
            attachFailCounts.delete(turnKey);
            for (const id of attIds) consumedAttachmentIds.add(id);
            if (attIds.length && hasBridgeTransport()) {
              sendToolBridgeMsg({
                type: 'ACK_PENDING_ATTACHMENTS',
                port: matchedPort,
                project: activeProj,
                ids: attIds,
              }).catch(() => {});
            }
            const isFr = /\b(etapes?|suite|termines?|terminee?s?|fichiers?|images?|captures?|voir|regarde|analyse|continu\w*)\b/i.test(
              cleanText.normalize ? cleanText.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : cleanText
            );
            const basePrompt = buildAttachmentFollowUpPrompt(attachLabels, { isFrench: isFr });
            pendingAttachSend = {
              turnKey, signature: toolTurnSignature(lastTurn, cleanText), basePrompt, lastTurn, rawText, cleanText,
              turnCount: turns.length, attached: attRes.attached, via: attRes.via, labels: attachLabels,
            };
            await submitAttachPrompt(pendingAttachSend, flight);
          } else if (attRes && attRes.cancelled) {
            releaseClaim();
            addLog('stop', `File(s) not attached: ${whyCancelled(flight)}`, false);
          } else {
            const errMsg = (attRes && attRes.error) || 'unknown error';
            const missingPermanent = isPermanentMissingAttachmentError(errMsg);
            if (attIds.length && missingPermanent) {
              for (const id of attIds) consumedAttachmentIds.add(id);
              if (hasBridgeTransport()) {
                sendToolBridgeMsg({
                  type: 'ACK_PENDING_ATTACHMENTS',
                  port: matchedPort,
                  project: activeProj,
                  ids: attIds,
                }).catch(() => {});
              }
            } else {
              releaseClaim();
            }
            if (effectiveDecision.reason === 'mcp_auto_attach' && missingPermanent) {
              attachFailCounts.delete(turnKey);
              addLog('attach', `Skipped missing pending attachment(s): ${errMsg}`, false);
              state.status = 'waiting';
              state.statusReason = 'Skipped missing temp attachment(s) — continuing...';
              settleTimer = setTimeout(() => {
                settleTimer = null;
                actAfterSettle().catch(() => {});
              }, 250);
              return;
            }
            const fails = Number(attachFailCounts.get(turnKey) || 0) + 1;
            attachFailCounts.set(turnKey, fails);
            addLog('attach', `Attach failed (attempt ${fails}/2): ${errMsg}`, false);
            if (fails >= 2) {
              // Never fall through to a blind Continue prompt when requested media failed to attach.
              stopNow(`Auto-attach failed after ${fails} attempts: ${errMsg}`, true);
            } else {
              state.status = 'waiting';
              state.statusReason = 'Attach failed — retrying once...';
              settleTimer = setTimeout(() => {
                settleTimer = null;
                actAfterSettle().catch(() => {});
              }, 1600);
            }
          }
          return;
        }
        if (effectiveDecision.action === 'click_retry' && retryBtn && (isRetryableErrorText(errorText) || effectiveDecision.isThrottleRecovery)) {
          if (!effectiveDecision.isThrottleRecovery) {
            state.consecutiveRetries += 1;
          } else {
            waitedThrottleKey = '';
          }
          state.lastActionAt = Date.now();
          recordHourlyAction();
          retryBtn.click();
          state.status = 'sent';
          state.statusReason = effectiveDecision.isThrottleRecovery
            ? `Resumed after anti-flood cooldown (clicked Retry)`
            : `Retry #${state.consecutiveRetries}/${state.maxRetries}`;
          addLog('retry', state.statusReason, true);
          return;
        }
        if (effectiveDecision.action === 'send_retry') {
          const isThrottleRec = Boolean(effectiveDecision.isThrottleRecovery);
          if (isThrottleRec) waitedThrottleKey = ''; else state.consecutiveRetries += 1;
          state.lastActionAt = Date.now();
          const reuseTool = Boolean(isThrottleRec && adapter.supportsToolBridge && state.lastToolResultPayload && (state.lastSubmittedPrompt === state.lastToolResultPayload || parseTurnFrequencyThrottle(cleanText) || parseFrequencyThrottle(errorText)));
          const basePrompt = reuseTool ? state.lastToolResultPayload : buildContinuationPrompt(snapshot, state, state.consecutiveCount + 1);
          recordAutoInjectedPrompt(basePrompt);
          const sendRes = await adapter.submitPrompt(document, basePrompt, { allowNonEmpty: true, allowStaleOnly: true, lastSubmittedPrompt: state.lastSubmittedPrompt, autoInjectedPrompts: state.autoInjectedPrompts });
          if (sendRes && (sendRes === true || sendRes.ok)) {
            recordHourlyAction();
            state.consecutiveSubmitFails = 0;
            state.lastSubmittedPrompt = basePrompt;
            state.composerDraftArmed = false;
            if (cleanText && !isThrottleRec) {
              state.previousTexts.push(cleanText);
              if (state.previousTexts.length > 6) state.previousTexts.shift();
              seenTurnKeys.add(turnKey);
            }
            lastProcessedEl = lastTurn;
            lastProcessedRaw = rawText;
            markTurnActed(lastTurn, turns.length, cleanText);
            state.status = 'sent';
            state.statusReason = isThrottleRec
              ? (reuseTool ? 'Resent tool results after anti-flood cooldown' : 'Resumed after anti-flood cooldown')
              : `Retry prompt #${state.consecutiveRetries}/${state.maxRetries}`;
            addLog('retry', state.statusReason, true);
          } else {
            if (sendRes && sendRes.hasUserDraft) {
              state.consecutiveRetries = Math.max(0, state.consecutiveRetries - 1);
              const dNow = inspectLiveDraft(false);
              state.lastDraftInfo = dNow.hasDraft ? dNow : null;
              state.status = 'composer_draft';
              state.statusReason = formatDraftReason(dNow) || 'Waiting: unsent draft in composer';
            } else if (sendRes && sendRes.hasUserAttachment) {
              state.consecutiveRetries = Math.max(0, state.consecutiveRetries - 1);
              const dNow = inspectLiveDraft(false);
              state.lastDraftInfo = dNow.hasDraft ? dNow : null;
              state.status = 'composer_attachment';
              state.statusReason = formatDraftReason(dNow) || 'Waiting: unsent attachment in composer';
            } else {
              state.consecutiveSubmitFails = Number(state.consecutiveSubmitFails || 0) + 1;
              if (state.consecutiveSubmitFails < 3) {
                state.consecutiveRetries = Math.max(0, state.consecutiveRetries - 1);
                state.status = 'waiting';
                state.statusReason = `Transient submit retry (${state.consecutiveSubmitFails}/2): ${(sendRes && sendRes.reason) || 'composer busy'}`;
                addLog('retry', state.statusReason, true);
                setTimeout(() => { if (state.enabled && !state.inFlight) evaluatePage().catch(() => {}); }, 2500);
              } else {
                stopNow((sendRes && sendRes.reason) || 'Could not submit retry prompt', true);
              }
            }
          }
          return;
        }
        if (effectiveDecision.action === 'click_continue' && continueBtn) {
          state.consecutiveCount += 1;
          state.consecutiveRetries = 0;
          state.allowCount = 0;
          state.lastActionAt = Date.now();
          recordHourlyAction();
          if (cleanText) {
            state.previousTexts.push(cleanText);
            if (state.previousTexts.length > 6) state.previousTexts.shift();
            seenTurnKeys.add(turnKey);
          }
          lastProcessedEl = lastTurn;
          lastProcessedRaw = rawText;
          markTurnActed(lastTurn, turns.length, cleanText);
          continueBtn.click();
          state.status = 'sent';
          state.statusReason = `Continue button #${state.consecutiveCount}/${state.maxConsecutive}`;
          addLog('continue', `Clicked Continue (${state.consecutiveCount}/${state.maxConsecutive})`, true);
          return;
        }
        if (effectiveDecision.action === 'click_confirm' && confirmBtn) {
          const btnLabel = cleanButtonLabel(confirmBtn) || 'Yes';
          state.consecutiveCount += 1;
          state.consecutiveRetries = 0;
          state.allowCount = 0;
          state.lastActionAt = Date.now();
          recordHourlyAction();
          if (cleanText) {
            state.previousTexts.push(cleanText);
            if (state.previousTexts.length > 6) state.previousTexts.shift();
            seenTurnKeys.add(turnKey);
          }
          lastProcessedEl = lastTurn;
          lastProcessedRaw = rawText;
          markTurnActed(lastTurn, turns.length, cleanText);
          confirmBtn.click();
          state.status = 'sent';
          state.statusReason = `Clicked "${btnLabel}" #${state.consecutiveCount}/${state.maxConsecutive}`;
          addLog('continue', `Clicked "${btnLabel}" (${state.consecutiveCount}/${state.maxConsecutive})`, true);
          return;
        }
        if (effectiveDecision.action === 'send_prompt') {
          const nextNum = state.consecutiveCount + 1;
          const isCtxRecovery = Boolean(effectiveDecision.isContextRecovery);
          const basePrompt = buildContinuationPrompt(
            snapshot,
            Object.assign({}, state, { isContextRecovery: isCtxRecovery, closingReason: effectiveDecision.closingReason }),
            nextNum
          );
          // Duplicate-send guard: if the latest visible user turn already contains this exact prompt
          // and no real assistant answer followed (e.g. Gemini MCP reconnect/render race), wait instead of re-sending.
          const userTurnsBefore = typeof adapter.findUserTurns === 'function' ? adapter.findUserTurns(document) : [];
          const lastUserEl = userTurnsBefore.length ? userTurnsBefore[userTurnsBefore.length - 1] : null;
          const lastUserTxt = lastUserEl ? String(lastUserEl.textContent || '').trim() : '';
          if (
            lastUserTxt &&
            normalizeForCompare(lastUserTxt) === normalizeForCompare(basePrompt) &&
            (!cleanText || isMcpConnectingText(cleanText))
          ) {
            state.status = 'awaiting_response';
            state.statusReason = 'Waiting for model response (prompt already sent)...';
            return;
          }
          recordAutoInjectedPrompt(basePrompt);
          const isResentClosing = Boolean(effectiveDecision.isWrapUp && state.sessionWrapUpSent);
          const retriesBefore = state.consecutiveRetries;
          const sendRes = await adapter.submitPrompt(document, basePrompt, {
            allowNonEmpty: true,
            allowStaleOnly: true,
            lastSubmittedPrompt: state.lastSubmittedPrompt,
            autoInjectedPrompts: state.autoInjectedPrompts,
          });
          const sentOk = Boolean(sendRes && (sendRes === true || sendRes.ok));
          if (!sentOk) {
            if (sendRes && sendRes.hasUserDraft) {
              const dNow = inspectLiveDraft(false);
              state.lastDraftInfo = dNow.hasDraft ? dNow : null;
              state.status = 'composer_draft';
              state.statusReason = formatDraftReason(dNow) || 'Waiting: unsent draft in composer';
              return;
            }
            if (sendRes && sendRes.hasUserAttachment) {
              const dNow = inspectLiveDraft(false);
              state.lastDraftInfo = dNow.hasDraft ? dNow : null;
              state.status = 'composer_attachment';
              state.statusReason = formatDraftReason(dNow) || 'Waiting: unsent attachment in composer';
              return;
            }
            if (adapter.isGenerating(document)) {
              state.consecutiveSubmitFails = 0;
              state.lastSubmittedPrompt = basePrompt;
              state.consecutiveCount = nextNum;
              if (effectiveDecision.isWrapUp) { state.sessionWrapUpSent = true; state.closingDue = ''; }
              state.allowCount = 0;
              state.lastActionAt = Date.now();
              if (cleanText) seenTurnKeys.add(turnKey);
              lastProcessedEl = lastTurn;
              lastProcessedRaw = rawText;
              markTurnActed(lastTurn, turns.length, cleanText);
              state.status = 'generating';
              state.statusReason = 'Model responding...';
              return;
            }
            state.consecutiveSubmitFails = Number(state.consecutiveSubmitFails || 0) + 1;
            if (state.consecutiveSubmitFails < 3) {
              state.status = 'waiting';
              state.statusReason = `Transient submit retry (${state.consecutiveSubmitFails}/2): ${(sendRes && sendRes.reason) || 'composer busy'}`;
              addLog('retry', state.statusReason, true);
              setTimeout(() => { if (state.enabled && !state.inFlight) evaluatePage().catch(() => {}); }, 2500);
              return;
            }
            stopNow((sendRes && sendRes.reason) || 'Could not submit continuation prompt', true);
            return;
          }
          state.consecutiveSubmitFails = 0;
          state.lastSubmittedPrompt = basePrompt;
          state.composerDraftArmed = false;
          state.consecutiveCount = nextNum;
          state.consecutiveRetries = 0;
          state.amnesiaRecoveryCount = isCtxRecovery ? (Number(state.amnesiaRecoveryCount || 0) + 1) : 0;
          state.allowCount = 0;
          state.lastActionAt = Date.now();
          recordHourlyAction();
          if (cleanText) {
            if (!isContextAmnesiaReply(cleanText)) {
              state.previousTexts.push(cleanText);
              if (state.previousTexts.length > 6) state.previousTexts.shift();
            }
            seenTurnKeys.add(turnKey);
          }
          lastProcessedEl = lastTurn;
          lastProcessedRaw = rawText;
          markTurnActed(lastTurn, turns.length, cleanText);
          const sentQuotaEval = resolveEffectiveUsageQuota(snapshot, state, nextNum);
          const wasWrapUp = Boolean(effectiveDecision.isWrapUp || sentQuotaEval.triggered);
          if (wasWrapUp) {
            state.sessionWrapUpSent = true;
            state.closingDue = '';
            // A closing the site answered with an error counts as a retry, so it cannot go on for ever.
            if (isResentClosing) state.consecutiveRetries = retriesBefore + 1;
            state.status = 'sent';
            const why = sentQuotaEval.triggered ? `${sentQuotaEval.source}=${sentQuotaEval.pct}% >= ${sentQuotaEval.threshold}%` : effectiveDecision.reason;
            state.statusReason = `Auto wrap-up sent (${why}) \u2014 will stop after this turn`;
            addLog('wrapup', state.statusReason, true);
          } else {
            state.status = 'sent';
            state.statusReason = `Auto-continued #${state.consecutiveCount}/${state.maxConsecutive} (${effectiveDecision.reason})`;
            addLog('continue', `Auto-continued #${state.consecutiveCount} (${effectiveDecision.reason})`, true);
          }
        }
      } finally {
        state.inFlight = false;
        render();
      }
      } finally {
        actAfterSettleRunning = false;
      }
    }

    // Track user typing inside the chat composer & reset counters on manual submit
    const onDocInput = ev => {
      if (!ev.isTrusted || state.inFlight) return;
      const target = ev.target;
      if (!target || target === host || (target.closest && target.closest('#rebound-autocontinue-host, #gm-neon-dock-wrap'))) return;
      const composer = adapter.findComposer(document);
      if (!composer || (target !== composer && !composer.contains(target))) return;
      state.lastComposerInputAt = Date.now();
      state.dismissedDraftSig = '';
      state.idleDraftSince = 0;
      state.idleDraftRemainingSec = 0;
      state.idleDraftPausedSig = '';
      state.manualMergeBypassSig = '';
      const draftNow = inspectLiveDraft(false);
      if (state.queuedDraftSig) {
        const curSig = draftNow.hasDraft ? draftNow.signature : '';
        if (curSig !== state.queuedDraftSig) {
          state.queuedDraftSig = '';
          state.queuedDraftAt = 0;
          render();
        }
      }
      if (!draftNow.hasDraft) {
        state.composerDraftArmed = false;
      } else if (state.enabled && adapter.isGenerating(document)) {
        state.composerDraftArmed = true;
      }
      if (adapter.supportsToolBridge && CA) {
        updateComposerAutocomplete(composer);
      }
    };
    const onDocKeydown = ev => {
      if (ev.key === 'Escape' && state.drawerOpen && !acMenuState.open) {
        state.drawerOpen = false;
        render();
        return;
      }
      if (!ev.isTrusted || state.inFlight) return;
      // Enter that validates an IME composition (Chinese, Japanese, Korean...) belongs to the page.
      if (ev.isComposing || ev.keyCode === 229) return;
      const target = ev.target;
      if (!target || target === host || (target.closest && target.closest('#rebound-autocontinue-host, #gm-neon-dock-wrap'))) return;
      const composer = adapter.findComposer(document);
      if (!composer || (target !== composer && !composer.contains(target))) return;

      // Handle @file / /command autocomplete navigation first
      if (acMenuState.open) {
        if (ev.key === 'ArrowDown') {
          ev.preventDefault();
          acMenuState.idx = (acMenuState.idx + 1) % acMenuState.items.length;
          renderAutocompleteMenu();
          return;
        }
        if (ev.key === 'ArrowUp') {
          ev.preventDefault();
          acMenuState.idx = (acMenuState.idx - 1 + acMenuState.items.length) % acMenuState.items.length;
          renderAutocompleteMenu();
          return;
        }
        if (ev.key === 'Escape') {
          ev.preventDefault();
          closeAutocompleteMenu();
          return;
        }
        if (ev.key === 'Tab' || (ev.key === 'Enter' && !ev.shiftKey)) {
          ev.preventDefault();
          if (typeof ev.stopImmediatePropagation === 'function') ev.stopImmediatePropagation();
          ev.stopPropagation();
          applyAutocompleteItem(acMenuState.items[acMenuState.idx]);
          return;
        }
      }

      if (ev.key !== 'Enter' || ev.shiftKey) return;
      const submittedTxt = getEditableText(composer);
      const hasDraft = Boolean(
        submittedTxt ||
        (typeof adapter.hasComposerAttachment === 'function' && adapter.hasComposerAttachment(document))
      );
      const turnBusy = adapter.isGenerating(document) ||
        (typeof adapter.hasPendingUnansweredUserTurn === 'function' && adapter.hasPendingUnansweredUserTurn(document));

      // Slash commands (/pack, /handoff, /plan, /diff, /git, /tools) & 1st-message auto-arming on blank chat
      if (!turnBusy && adapter.supportsToolBridge && CA && submittedTxt) {
        if (/^\/(pack|handoff|plan|diff|git|tools)\b/i.test(submittedTxt.trim())) {
          ev.preventDefault();
          if (typeof ev.stopImmediatePropagation === 'function') ev.stopImmediatePropagation();
          ev.stopPropagation();
          handleChatSlashCommand(composer, submittedTxt).catch(() => {});
          return;
        }
        if (shouldInterceptFirstMessageArm(submittedTxt)) {
          ev.preventDefault();
          if (typeof ev.stopImmediatePropagation === 'function') ev.stopImmediatePropagation();
          ev.stopPropagation();
          maybeAutoArmFirstMessage(composer, submittedTxt).catch(() => {});
          return;
        }
      }
      if (turnBusy) {
        // Pressing Enter while the model is still streaming does NOT submit on Gemini Web;
        // arm the draft AND queue it for automatic single-shot send as soon as the turn finishes.
        if (hasDraft) {
          state.composerDraftArmed = true;
          const liveDraft = inspectLiveDraft(false);
          const qSig = (liveDraft && liveDraft.hasDraft && liveDraft.signature)
            || (submittedTxt ? `txt:${fnv1aHex(normalizeForCompare(submittedTxt))}` : '');
          if (state.enabled && qSig) {
            state.queuedDraftSig = qSig;
            state.queuedDraftAt = Date.now();
            state.idleDraftSince = 0;
            state.idleDraftRemainingSec = 0;
            state.idleDraftPausedSig = '';
            state.lastDraftInfo = liveDraft && liveDraft.hasDraft ? liveDraft : null;
            state.statusReason = state.status === 'awaiting_response'
              ? 'Waiting for model response... (draft queued to send next)'
              : 'Model responding... (draft queued to send next)';
            addLog('info', 'Draft queued — will send automatically when this turn finishes', true);
            render();
          }
        }
        return;
      }
      if (hasDraft && state.safePending && state.safePending.kind === 'prefill_draft' && normalizeForCompare(submittedTxt) === normalizeForCompare(state.safePending.prompt)) {
        const sp = state.safePending;
        clearSafePending({ markSeen: true });
        recordHourlyAction();
        state.lastSubmittedPrompt = sp.prompt;
        if (sp.isWrapUp) state.sessionWrapUpSent = true;
        state.consecutiveCount += 1;
        state.consecutiveRetries = 0;
        state.lastActionAt = Date.now();
        state.status = 'awaiting_response';
        state.statusReason = `Safe mode: sent #${state.consecutiveCount}/${formatTurnCap(state.maxConsecutive)}`;
        addLog('continue', state.statusReason, true);
        render();
        return;
      }
      if (state.safePending && hasDraft) {
        clearSafePending({ markSeen: true });
      }
      if (state.enabled && submittedTxt) {
        const curManualSig = `txt:${fnv1aHex(normalizeForCompare(submittedTxt))}`;
        const hasRichChip = Boolean(
          composer && typeof composer.querySelector === 'function' &&
          composer.querySelector('[contenteditable="false"], [data-lexical-decorator="true"]')
        );
        const probeMerge = (!hasRichChip && state.manualMergeBypassSig !== curManualSig)
          ? mergeUserMessageWithContinuation(submittedTxt, '', {
              isTerminalTurn: true,
              lastSubmittedPrompt: state.lastSubmittedPrompt,
              extraStaleList: state.autoInjectedPrompts,
            })
          : { merged: false };
        if (probeMerge.merged) {
          ev.preventDefault();
          if (typeof ev.stopImmediatePropagation === 'function') ev.stopImmediatePropagation();
          ev.stopPropagation();
          sendExistingUserDraft('manual_merged').catch(() => {});
          return;
        }
      }
      state.manualMergeBypassSig = '';
      state.composerDraftArmed = false;
      state.queuedDraftSig = '';
      state.queuedDraftAt = 0;
      state.idleDraftSince = 0;
      state.idleDraftRemainingSec = 0;
      state.idleDraftPausedSig = '';
      state.lastComposerInputAt = 0;
      state.lastComposerAttachAt = 0;
      state.dismissedDraftSig = '';
      state.lastDraftInfo = null;
      if (hasDraft) {
        state.lastUserSubmitAt = Date.now();
        state.lastUserSubmittedText = submittedTxt;
      }
      state.consecutiveCount = 0;
      state.consecutiveRetries = 0;
      state.allowCount = 0;
      state.asyncWaitStreak = 0;
      const alreadyHighQuota = isUsageNearLimit();
      if (!alreadyHighQuota) {
        state.sessionWrapUpSent = false;
      }
      state.sessionActivitySinceMs = Date.now();
      waitedTurnKey = '';
      clearDelayState();
      clearActedTurn();
      state.previousTexts = [];
      if (hasDraft && (state.status === 'composer_draft' || state.status === 'composer_attachment')) {
        state.status = 'awaiting_response';
        state.statusReason = 'Waiting for model response...';
        render();
        setTimeout(() => { evaluatePage().catch(() => {}); }, 450);
      }
      if (state.pausedByManualStop && hasDraft) {
        addLog('info', 'User sent a new message — resuming Auto-Continue', true);
        setEnabled(true);
      }
    };
    const onDocClick = ev => {
      if (!ev.isTrusted) return;
      const target = ev.target;
      if (!target || target === host || (target.closest && target.closest('#rebound-autocontinue-host, #gm-neon-dock-wrap'))) return;
      const stopBtn = typeof adapter.findStopButton === 'function' ? adapter.findStopButton(document) : null;
      if (stopBtn && (target === stopBtn || stopBtn.contains(target))) {
        if (state.enabled) {
          pauseAfterManualStop('Paused: you clicked Stop (send a message to resume)');
        }
        return;
      }
      if (state.inFlight) return;
      const zoneClick = typeof adapter.findComposerZone === 'function' ? adapter.findComposerZone(document) : adapter.findComposer(document);
      if (zoneClick && (target === zoneClick || zoneClick.contains(target)) && isMicLaunchButton(target)) {
        state.lastVoiceBtnClickAt = Date.now();
        state.dismissedDraftSig = '';
        state.idleDraftSince = 0;
        state.idleDraftRemainingSec = 0;
      }
      const sendBtn = typeof adapter.findSendButton === 'function' ? adapter.findSendButton(document) : null;
      const clickedSend = (sendBtn && (target === sendBtn || sendBtn.contains(target)))
        || (target.closest && target.closest('button.send-button') && !adapter.isGenerating(document));
      if (state.safePending && state.safePending.kind === 'highlight_button' && highlightedSafeBtn && (target === highlightedSafeBtn || (typeof highlightedSafeBtn.contains === 'function' && highlightedSafeBtn.contains(target)))) {
        const sp = state.safePending;
        clearSafePending({ markSeen: sp.buttonKind !== 'allow' });
        recordHourlyAction();
        state.lastActionAt = Date.now();
        if (sp.buttonKind === 'allow') {
          state.allowCount += 1;
          state.lastAllowAt = Date.now();
          state.status = 'watching';
          state.statusReason = `Safe mode: approved "${sp.buttonLabel}" (#${state.allowCount})`;
          addLog('allow', state.statusReason, true);
        } else if (sp.buttonKind === 'retry') {
          waitedThrottleKey = '';
          state.consecutiveRetries += 1;
          state.status = 'awaiting_response';
          state.statusReason = `Safe mode: retried #${state.consecutiveRetries}/${state.maxRetries}`;
          addLog('retry', state.statusReason, true);
        } else {
          state.consecutiveCount += 1;
          state.consecutiveRetries = 0;
          state.continueClickCount = Number(state.continueClickCount || 0) + (sp.buttonKind === 'continue' ? 1 : 0);
          state.status = 'awaiting_response';
          state.statusReason = `Safe mode: clicked "${sp.buttonLabel}" #${state.consecutiveCount}/${formatTurnCap(state.maxConsecutive)}`;
          addLog('continue', state.statusReason, true);
        }
        render();
        return;
      }
      if (clickedSend) {
        const comp = adapter.findComposer(document);
        const submittedTxt = comp ? getEditableText(comp) : '';
        const hasDraft = Boolean(
          submittedTxt ||
          (typeof adapter.hasComposerAttachment === 'function' && adapter.hasComposerAttachment(document))
        );
        if (hasDraft && state.safePending && state.safePending.kind === 'prefill_draft' && normalizeForCompare(submittedTxt) === normalizeForCompare(state.safePending.prompt)) {
          const sp = state.safePending;
          clearSafePending({ markSeen: true });
          recordHourlyAction();
          state.lastSubmittedPrompt = sp.prompt;
          if (sp.isWrapUp) state.sessionWrapUpSent = true;
          state.consecutiveCount += 1;
          state.consecutiveRetries = 0;
          state.lastActionAt = Date.now();
          state.status = 'awaiting_response';
          state.statusReason = `Safe mode: sent #${state.consecutiveCount}/${formatTurnCap(state.maxConsecutive)}`;
          addLog('continue', state.statusReason, true);
          render();
          return;
        }
        if (state.safePending && hasDraft) {
          clearSafePending({ markSeen: true });
        }
        if (adapter.supportsToolBridge && CA && submittedTxt && !adapter.isGenerating(document)) {
          if (/^\/(pack|handoff|plan|diff|git|tools)\b/i.test(submittedTxt.trim())) {
            ev.preventDefault();
            if (typeof ev.stopImmediatePropagation === 'function') ev.stopImmediatePropagation();
            ev.stopPropagation();
            handleChatSlashCommand(comp, submittedTxt).catch(() => {});
            return;
          }
          if (shouldInterceptFirstMessageArm(submittedTxt)) {
            ev.preventDefault();
            if (typeof ev.stopImmediatePropagation === 'function') ev.stopImmediatePropagation();
            ev.stopPropagation();
            maybeAutoArmFirstMessage(comp, submittedTxt).catch(() => {});
            return;
          }
        }
        if (state.enabled && submittedTxt && !adapter.isGenerating(document)) {
          const curManualSig = `txt:${fnv1aHex(normalizeForCompare(submittedTxt))}`;
          const hasRichChip = Boolean(
            comp && typeof comp.querySelector === 'function' &&
            comp.querySelector('[contenteditable="false"], [data-lexical-decorator="true"]')
          );
          const probeMerge = (!hasRichChip && state.manualMergeBypassSig !== curManualSig)
            ? mergeUserMessageWithContinuation(submittedTxt, '', {
                isTerminalTurn: true,
                lastSubmittedPrompt: state.lastSubmittedPrompt,
                extraStaleList: state.autoInjectedPrompts,
              })
            : { merged: false };
          if (probeMerge.merged) {
            ev.preventDefault();
            if (typeof ev.stopImmediatePropagation === 'function') ev.stopImmediatePropagation();
            ev.stopPropagation();
            sendExistingUserDraft('manual_merged').catch(() => {});
            return;
          }
        }
        state.manualMergeBypassSig = '';
        state.composerDraftArmed = false;
        state.queuedDraftSig = '';
        state.queuedDraftAt = 0;
        state.idleDraftSince = 0;
        state.idleDraftRemainingSec = 0;
        state.idleDraftPausedSig = '';
        state.manualMergeBypassSig = '';
        state.lastComposerInputAt = 0;
        state.lastComposerAttachAt = 0;
        state.dismissedDraftSig = '';
        state.lastDraftInfo = null;
        if (hasDraft) {
          state.lastUserSubmitAt = Date.now();
          state.lastUserSubmittedText = submittedTxt;
        }
        state.consecutiveCount = 0;
        state.consecutiveRetries = 0;
        state.consecutiveSubmitFails = 0;
        state.allowCount = 0;
        const alreadyHighClick = isUsageNearLimit();
        if (!alreadyHighClick) {
          state.sessionWrapUpSent = false;
        }
        state.sessionActivitySinceMs = Date.now();
        clearActedTurn();
        state.previousTexts = [];
        if (hasDraft && (state.status === 'composer_draft' || state.status === 'composer_attachment')) {
          state.status = 'awaiting_response';
          state.statusReason = 'Waiting for model response...';
          render();
          setTimeout(() => { evaluatePage().catch(() => {}); }, 450);
        }
        if (state.pausedByManualStop && hasDraft) {
          addLog('info', 'User sent a new message — resuming Auto-Continue', true);
          setEnabled(true);
        }
      }
    };
    const onDocComposerPasteOrDrop = ev => {
      if (!ev.isTrusted || state.inFlight) return;
      const target = ev.target;
      if (!target || target === host || (target.closest && target.closest('#rebound-autocontinue-host'))) return;
      const zone = typeof adapter.findComposerZone === 'function' ? adapter.findComposerZone(document) : adapter.findComposer(document);
      if (zone && (target === zone || zone.contains(target))) {
        const nowTs = Date.now();
        state.lastComposerInputAt = nowTs;
        state.lastComposerAttachAt = nowTs;
        state.dismissedDraftSig = '';
        state.idleDraftSince = 0;
        state.idleDraftRemainingSec = 0;
        state.idleDraftPausedSig = '';
        state.queuedDraftSig = '';
        state.queuedDraftAt = 0;
      }
    };
    const onDocFileChange = ev => {
      if (!ev.isTrusted || state.inFlight) return;
      const target = ev.target;
      if (target && target.tagName === 'INPUT' && target.type === 'file' && target.files && target.files.length > 0) {
        state.lastComposerAttachAt = Date.now();
        state.dismissedDraftSig = '';
        state.idleDraftSince = 0;
        state.idleDraftRemainingSec = 0;
        state.idleDraftPausedSig = '';
        state.queuedDraftSig = '';
        state.queuedDraftAt = 0;
      }
    };
    const onDocPointerDown = ev => {
      if (!state.drawerOpen) return;
      const path = typeof ev.composedPath === 'function' ? ev.composedPath() : [];
      const target = ev.target;
      const inside = path.includes(host)
        || Boolean(target && (target === host || (target.closest && target.closest('#rebound-autocontinue-host'))));
      if (inside) return;
      state.drawerOpen = false;
      render();
    };
    document.addEventListener('pointerdown', onDocPointerDown, true);
    document.addEventListener('input', onDocInput, true);
    document.addEventListener('paste', onDocComposerPasteOrDrop, true);
    document.addEventListener('drop', onDocComposerPasteOrDrop, true);
    document.addEventListener('change', onDocFileChange, true);
    document.addEventListener('keydown', onDocKeydown, true);
    document.addEventListener('click', onDocClick, true);

    // ---- Shadow DOM UI (pure DOM, zero innerHTML) ----
    const host = document.createElement('div');
    host.id = 'rebound-autocontinue-host';
    function mountHost() {
      document.querySelectorAll('#rebound-autocontinue-host').forEach(el => {
        if (el !== host) el.remove();
      });
      if (host.isConnected) return;
      const root = document.documentElement || document.body;
      if (root) root.appendChild(host);
    }
    mountHost();
    const shadow = host.attachShadow({ mode: 'open' });

    const CSS = `
      :host { all: initial; font-family: system-ui, -apple-system, Segoe UI, Roboto, sans-serif; color: #e6edf3; }
      :host([data-rebound-passthrough="1"]), :host([data-rebound-passthrough="1"]) * { pointer-events: none !important; }
      * { box-sizing: border-box; }
      .wrap { position: fixed; right: 18px; bottom: 18px; z-index: 2147482900; display: flex; flex-direction: column; align-items: flex-end; gap: 8px; }
      .wrap.dragging .pill { cursor: grabbing; box-shadow: 0 12px 32px rgba(37,99,235,0.35), 0 4px 16px rgba(0,0,0,0.55); border-color: #60a5fa; }
      .seg-modes { display: inline-flex; background: #0b0f17; border: 1px solid #2a3548; border-radius: 7px; padding: 2px; gap: 2px; }
      .seg-mode-btn { background: transparent; color: #94a3b8; border: 0; border-radius: 5px; padding: 4px 8px; font-size: 11px; font-weight: 600; cursor: pointer; white-space: nowrap; transition: background .12s, color .12s; }
      .seg-mode-btn:hover { color: #e2e8f0; background: #172033; }
      .seg-mode-btn.active { background: #2563eb; color: #fff; }
      .pill { display: inline-flex; align-items: center; gap: 6px; padding: 6px 10px; border-radius: 999px; background: rgba(17, 23, 36, 0.86); backdrop-filter: blur(14px); -webkit-backdrop-filter: blur(14px); border: 1px solid rgba(96, 165, 250, 0.24); color: #e6edf3; font-size: 11.5px; font-weight: 600; cursor: pointer; box-shadow: 0 8px 26px rgba(0,0,0,0.42), inset 0 1px 0 rgba(255,255,255,0.06); user-select: none; transition: border-color .15s, box-shadow .15s, transform .12s, padding .15s; }
      .pill:hover { border-color: rgba(96, 165, 250, 0.62); box-shadow: 0 10px 30px rgba(0,0,0,0.52), 0 0 0 1px rgba(96,165,250,0.18); }
      .pill.collapsed { padding: 5px 7px; gap: 5px; }
      .pill-grip { display: inline-flex; align-items: center; color: #64748b; font-size: 11px; cursor: grab; padding: 0 2px; line-height: 1; letter-spacing: -1px; }
      .pill-grip:hover { color: #cbd5e1; }
      .pill-collapse-btn { background: transparent; color: #64748b; border: 0; border-radius: 999px; width: 18px; height: 18px; display: inline-flex; align-items: center; justify-content: center; font-size: 13px; line-height: 1; cursor: pointer; padding: 0; }
      .pill-collapse-btn:hover { background: rgba(148,163,184,0.16); color: #e2e8f0; }
      .ctx-chip { font-size: 10px; font-weight: 700; padding: 1.5px 6px; border-radius: 999px; background: rgba(20,83,45,0.7); color: #86efac; font-variant-numeric: tabular-nums; white-space: nowrap; }
      .ctx-chip.warn { background: rgba(120,53,15,0.8); color: #fde68a; }
      .ctx-chip.critical, .ctx-chip.err { background: rgba(127,29,29,0.88); color: #fca5a5; }
      .ctx-chip.syncing { background: rgba(30,58,138,0.85); color: #93c5fd; }
      .ctx-chip.armed { background: rgba(20,83,45,0.82); color: #86efac; }
      .ctx-chip.auto-arm { background: rgba(120,53,15,0.78); color: #fde68a; }
      .r-strip { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 5px; }
      .r-chip { display: inline-flex; align-items: center; gap: 5px; padding: 4px 6px; border-radius: 8px; background: #0d121b; border: 1px solid #243044; font-size: 10.5px; color: #cbd5e1; min-width: 0; }
      .r-chip.ok { border-color: rgba(34,197,94,0.35); background: rgba(20,83,45,0.22); }
      .r-chip.warn { border-color: rgba(245,158,11,0.42); background: rgba(120,53,15,0.2); }
      .r-chip.err { border-color: rgba(239,68,68,0.48); background: rgba(127,29,29,0.26); color: #fecaca; }
      .r-chip.syncing { border-color: rgba(59,130,246,0.45); background: rgba(30,58,138,0.24); }
      .r-dot { width: 6px; height: 6px; border-radius: 50%; background: #64748b; flex-shrink: 0; }
      .r-dot.ok { background: #22c55e; }
      .r-dot.warn { background: #f59e0b; }
      .r-dot.err { background: #ef4444; }
      .r-dot.syncing { background: #3b82f6; animation: pulse 1s infinite; }
      .r-txt { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-weight: 600; }
      .r-banner { font-size: 11px; line-height: 1.35; padding: 6px 8px; border-radius: 8px; border: 1px solid rgba(239,68,68,0.48); background: rgba(127,29,29,0.26); color: #fecaca; }
      .r-banner.warn { border-color: rgba(245,158,11,0.42); background: rgba(120,53,15,0.22); color: #fde68a; }
      .tb-mode-row .seg-modes { width: 100%; display: grid; grid-template-columns: repeat(3, 1fr); }
      .tb-actions-row { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; }
      .sync-meta { margin-left: auto; font-size: 10.5px; color: #94a3b8; font-variant-numeric: tabular-nums; white-space: nowrap; }
      .adv-details { border: 1px solid #222c3c; border-radius: 9px; background: #0e131d; padding: 0; }
      .adv-details summary { cursor: pointer; padding: 7px 9px; font-size: 11px; font-weight: 600; color: #94a3b8; user-select: none; list-style-position: inside; }
      .adv-details summary:hover { color: #e2e8f0; }
      .adv-body { padding: 4px 9px 9px; display: flex; flex-direction: column; gap: 7px; border-top: 1px solid #1c2534; }
      .act-grid-sm { display: grid; grid-template-columns: repeat(2, 1fr); gap: 5px; }
      .ctx-meter { width: 100%; height: 5px; border-radius: 999px; background: #0b0f17; border: 1px solid #243044; overflow: hidden; }
      .ctx-meter-fill { height: 100%; background: #22c55e; transition: width .2s; }
      .ctx-meter-fill.warn { background: #f59e0b; }
      .ctx-meter-fill.critical { background: #ef4444; }
      .ac-menu { position: fixed; z-index: 2147482950; min-width: 240px; max-width: 380px; max-height: 220px; overflow-y: auto; background: rgba(15, 21, 34, 0.96); backdrop-filter: blur(12px); border: 1px solid rgba(96, 165, 250, 0.42); border-radius: 10px; box-shadow: 0 14px 36px rgba(0,0,0,0.55); padding: 4px; display: flex; flex-direction: column; gap: 2px; font-size: 11.5px; }
      .ac-menu[hidden] { display: none; }
      .ac-item { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 5px 8px; border-radius: 7px; border: 0; background: transparent; color: #e2e8f0; cursor: pointer; text-align: left; font-family: inherit; font-size: 11.5px; }
      .ac-item:hover, .ac-item.active { background: #1e3a8a; color: #fff; }
      .ac-item-main { font-family: ui-monospace, Consolas, monospace; font-size: 11px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
      .ac-item-sub { color: #94a3b8; font-size: 10.5px; white-space: nowrap; }
      .pill-icos { display: inline-flex; align-items: center; }
      .pill-ico { width: 17px; height: 17px; border-radius: 4px; object-fit: contain; flex-shrink: 0; background: rgba(255,255,255,0.06); }
      .pill-ico.custom { width: 22px; height: 22px; border-radius: 6px; padding: 1.5px; background: rgba(255,255,255,0.12); border: 1px solid rgba(96,165,250,0.62); box-shadow: 0 2px 8px rgba(37,99,235,0.34); }
      .pill-ico + .pill-ico { margin-left: -4px; box-shadow: 0 0 0 1.5px #141923; }
      .pill-ico.custom + .pill-ico.custom { margin-left: -3px; box-shadow: 0 0 0 1.5px #141923, 0 2px 8px rgba(37,99,235,0.34); }
      .proj-strip { display: flex; flex-wrap: wrap; gap: 5px; }
      .proj-chip { display: inline-flex; align-items: center; gap: 5px; padding: 3px 8px; border-radius: 999px; background: #0e131d; border: 1px solid #243044; font-size: 11px; color: #e2e8f0; max-width: 100%; cursor: pointer; }
      .proj-chip:hover { border-color: #4f8cff; }
      .proj-chip.active { background: #1d3557; border-color: #60a5fa; color: #eff6ff; }
      .proj-chip-ico { width: 14px; height: 14px; border-radius: 3px; object-fit: contain; flex-shrink: 0; }
      .proj-chip-ico.custom { width: 18px; height: 18px; border-radius: 5px; padding: 1px; background: rgba(255,255,255,0.1); border: 1px solid rgba(96,165,250,0.52); }
      .proj-chip-name { font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 150px; }
      .dot { width: 8px; height: 8px; border-radius: 50%; background: #64748b; flex-shrink: 0; }
      .dot.on { background: #22c55e; box-shadow: 0 0 0 3px rgba(34,197,94,0.22); }
      .dot.busy { background: #3b82f6; box-shadow: 0 0 0 3px rgba(59,130,246,0.3); animation: pulse 1s infinite; }
      .dot.warn { background: #f59e0b; box-shadow: 0 0 0 3px rgba(245,158,11,0.25); }
      @keyframes pulse { 0%,100% { opacity: 1; } 50% { opacity: .45; } }
      .stop-mini { background: #dc2626; color: #fff; border: 0; border-radius: 999px; padding: 3px 9px; font-size: 11px; font-weight: 700; cursor: pointer; }
      .stop-mini:hover { background: #b91c1c; }
      .send-mini { background: #2563eb; color: #fff; border: 0; border-radius: 999px; padding: 3px 9px; font-size: 11px; font-weight: 700; cursor: pointer; }
      .send-mini:hover { background: #1d4ed8; }
      .queue-mini { background: #b45309; color: #fff; border: 0; border-radius: 999px; padding: 3px 8px; font-size: 10.5px; font-weight: 700; cursor: pointer; }
      .queue-mini:hover { background: #92400e; }
      .toggle-mini { background: #16a34a; color: #fff; border: 0; border-radius: 999px; padding: 3px 9px; font-size: 11px; font-weight: 700; cursor: pointer; }
      .toggle-mini:hover { background: #15803d; }
      .state-tag { color: #94a3b8; font-size: 11px; font-weight: 500; }
      .drawer { width: 340px; max-width: calc(100vw - 28px); max-height: 74vh; overflow-y: auto; background: #111620; border: 1px solid #273245; border-radius: 14px; box-shadow: 0 18px 44px rgba(0,0,0,0.55); padding: 12px; display: flex; flex-direction: column; gap: 9px; font-size: 12px; }
      .drawer[hidden] { display: none; }
      .head { display: flex; align-items: center; justify-content: space-between; gap: 8px; border-bottom: 1px solid #222c3c; padding-bottom: 7px; }
      .title { font-size: 13px; font-weight: 700; display: flex; align-items: center; gap: 6px; }
      .badge { font-size: 10px; padding: 2px 6px; border-radius: 6px; background: #14532d; color: #86efac; font-weight: 600; }
      .card { background: #171e2b; border: 1px solid #243044; border-radius: 10px; padding: 9px; display: flex; flex-direction: column; gap: 7px; }
      .row { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
      .btn { background: #1e293b; color: #e2e8f0; border: 1px solid #334155; border-radius: 8px; padding: 6px 10px; font-size: 11.5px; font-weight: 600; cursor: pointer; }
      .btn:hover { background: #293548; }
      .btn.primary { background: #2563eb; border-color: #3b82f6; color: #fff; }
      .btn.danger { background: #dc2626; border-color: #ef4444; color: #fff; }
      .btn.sm { padding: 4px 8px; font-size: 11px; }
      input[type="number"], select, textarea { background: #0b0f17; color: #e2e8f0; border: 1px solid #2a3548; border-radius: 7px; padding: 5px 7px; font-size: 11.5px; font-family: inherit; }
      input[type="number"] { width: 64px; }
      select { max-width: 155px; }
      textarea { width: 100%; min-height: 52px; resize: vertical; }
      .muted { color: #94a3b8; font-size: 11px; }
      .log { display: flex; flex-direction: column; gap: 4px; max-height: 130px; overflow-y: auto; }
      .log-item { display: flex; justify-content: space-between; gap: 6px; font-size: 11px; padding: 4px 6px; border-radius: 6px; background: #0d121b; color: #cbd5e1; }
      .log-item.err { color: #fca5a5; }
      .confirm-box { background: #142033; border: 1px solid #3b82f6; border-radius: 9px; padding: 8px; display: flex; flex-direction: column; gap: 6px; }
      .confirm-title { font-size: 11.5px; font-weight: 700; color: #bfdbfe; }
      .turns-box { display: flex; flex-direction: column; gap: 6px; background: #0d121b; border: 1px solid #243044; border-radius: 8px; padding: 7px 8px; }
      .turns-top { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
      .turns-input { width: 64px; background: #141c2b; color: #f8fafc; border: 1px solid #3b82f6; border-radius: 6px; padding: 3px 6px; font-size: 12px; font-weight: 700; text-align: center; font-variant-numeric: tabular-nums; }
      .turns-input:focus { outline: none; box-shadow: 0 0 0 2px rgba(59,130,246,0.35); }
      .turns-presets { display: flex; flex-wrap: wrap; gap: 4px; }
      .turns-preset-btn { flex: 1 0 36px; background: #161f30; color: #cbd5e1; border: 1px solid #2a3548; border-radius: 6px; padding: 3px 6px; font-size: 11px; font-weight: 600; cursor: pointer; text-align: center; font-variant-numeric: tabular-nums; }
      .turns-preset-btn:hover { border-color: #4f8cff; color: #fff; }
      .turns-preset-btn.active { background: #2563eb; border-color: #3b82f6; color: #fff; }
    `;
    try {
      if (typeof CSSStyleSheet === 'function' && 'adoptedStyleSheets' in shadow) {
        const sheet = new CSSStyleSheet();
        sheet.replaceSync(CSS);
        shadow.adoptedStyleSheets = [sheet];
      } else {
        const st = document.createElement('style');
        st.textContent = CSS;
        shadow.appendChild(st);
      }
    } catch {
      const st = document.createElement('style');
      st.textContent = CSS;
      shadow.appendChild(st);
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
    const acMenu = document.createElement('div');
    acMenu.className = 'ac-menu';
    acMenu.hidden = true;
    wrap.append(drawer, pill);
    shadow.appendChild(wrap);
    shadow.appendChild(acMenu);

    function applySavedPillPosition() {
      if (!state.pillPos) {
        wrap.style.right = '18px';
        wrap.style.bottom = '18px';
        return;
      }
      const vw = typeof window !== 'undefined' ? Number(window.innerWidth || 1280) : 1280;
      const vh = typeof window !== 'undefined' ? Number(window.innerHeight || 720) : 720;
      const r = Math.max(8, Math.min(Math.max(8, vw - 72), Math.round(state.pillPos.right)));
      const b = Math.max(8, Math.min(Math.max(8, vh - 48), Math.round(state.pillPos.bottom)));
      wrap.style.right = `${r}px`;
      wrap.style.bottom = `${b}px`;
    }
    applySavedPillPosition();

    let pillDragMoved = false;
    let pillDragStart = null;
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
        state.pillPos = {
          right: Math.max(8, Math.min(Math.max(8, vw - 72), pillDragStart.right - dx)),
          bottom: Math.max(8, Math.min(Math.max(8, vh - 48), pillDragStart.bottom - dy)),
        };
        applySavedPillPosition();
      };
      const onUp = () => {
        window.removeEventListener('pointermove', onMove, true);
        window.removeEventListener('pointerup', onUp, true);
        wrap.classList.remove('dragging');
        if (pillDragMoved && state.pillPos) {
          try { localStorage.setItem(`rebound_ac_pill_pos_v1:${adapter.id}`, JSON.stringify(state.pillPos)); } catch { /* ignore */ }
        }
        pillDragStart = null;
      };
      window.addEventListener('pointermove', onMove, true);
      window.addEventListener('pointerup', onUp, true);
    });

    const acMenuState = { open: false, kind: '', items: [], idx: 0, start: 0, end: 0, composer: null };
    function closeAutocompleteMenu() {
      acMenuState.open = false;
      acMenuState.items = [];
      acMenu.hidden = true;
    }
    function applyAutocompleteItem(item) {
      const comp = acMenuState.composer;
      if (!comp || !item) { closeAutocompleteMenu(); return; }
      const raw = (comp.tagName === 'TEXTAREA' || comp.tagName === 'INPUT') ? String(comp.value || '') : String(comp.textContent || '');
      const insert = acMenuState.kind === 'at' ? `@${item.value} ` : `${item.value} `;
      const next = raw.slice(0, acMenuState.start) + insert + raw.slice(acMenuState.end);
      setComposerValueNative(comp, next);
      closeAutocompleteMenu();
      if (acMenuState.kind === 'slash' && (item.value === '/handoff' || item.value === '/tools')) {
        handleChatSlashCommand(comp, item.value).catch(() => {});
      }
    }
    function renderAutocompleteMenu() {
      if (!acMenuState.open || !acMenuState.items.length || !acMenuState.composer) {
        acMenu.hidden = true;
        return;
      }
      acMenu.replaceChildren();
      acMenuState.items.forEach((it, idx) => {
        const btn = document.createElement('button');
        btn.type = 'button';
        btn.className = 'ac-item' + (idx === acMenuState.idx ? ' active' : '');
        const m = document.createElement('span');
        m.className = 'ac-item-main';
        m.textContent = it.label;
        btn.append(m);
        if (it.sub) {
          const s = document.createElement('span');
          s.className = 'ac-item-sub';
          s.textContent = it.sub;
          btn.append(s);
        }
        btn.addEventListener('mousedown', ev => {
          ev.preventDefault();
          applyAutocompleteItem(it);
        });
        acMenu.append(btn);
      });
      try {
        const rect = acMenuState.composer.getBoundingClientRect();
        const vh = Number(window.innerHeight || 720);
        acMenu.style.left = `${Math.max(12, Math.round(rect.left))}px`;
        acMenu.style.bottom = `${Math.max(48, Math.round(vh - rect.top + 8))}px`;
      } catch { /* ignore */ }
      acMenu.hidden = false;
    }
    function updateComposerAutocomplete(composer) {
      if (!CA || !composer) { closeAutocompleteMenu(); return; }
      const raw = (composer.tagName === 'TEXTAREA' || composer.tagName === 'INPUT') ? String(composer.value || '') : String(composer.textContent || '');
      const caret = (typeof composer.selectionStart === 'number') ? composer.selectionStart : raw.length;
      const slash = CA.extractSlashQuery(raw, caret);
      if (slash && slash.matches.length) {
        acMenuState.open = true;
        acMenuState.kind = 'slash';
        acMenuState.items = slash.matches.map(c => ({ label: c.cmd, value: c.cmd, sub: c.desc }));
        acMenuState.idx = 0;
        acMenuState.start = slash.start;
        acMenuState.end = slash.end;
        acMenuState.composer = composer;
        renderAutocompleteMenu();
        return;
      }
      const atQ = CA.extractAtQuery(raw, caret);
      if (atQ) {
        acMenuState.composer = composer;
        acMenuState.kind = 'at';
        acMenuState.start = atQ.start;
        acMenuState.end = atQ.end;
        const showMatches = files => {
          const hits = CA.fuzzyMatchFiles(files, atQ.query, 8);
          if (!hits.length) { closeAutocompleteMenu(); return; }
          acMenuState.open = true;
          acMenuState.items = hits.map(f => ({ label: `@${f}`, value: f, sub: '' }));
          acMenuState.idx = 0;
          renderAutocompleteMenu();
        };
        if (state.toolBridgeFiles.length) {
          showMatches(state.toolBridgeFiles);
        } else {
          fetchToolBridgeProjectFiles(false).then(showMatches).catch(() => {});
        }
        return;
      }
      closeAutocompleteMenu();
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

    function getActiveProjectsMeta() {
      const gt = state.groundTruth;
      if (!gt || !Array.isArray(gt.projects)) return [];
      return gt.projects.filter(p => p && p.name);
    }

    function getDefaultIconSrc() {
      const gt = state.groundTruth;
      if (gt && typeof gt.defaultIconDataUrl === 'string' && gt.defaultIconDataUrl) {
        return gt.defaultIconDataUrl;
      }
      try {
        if (typeof chrome !== 'undefined' && chrome.runtime && typeof chrome.runtime.getURL === 'function') {
          return chrome.runtime.getURL('icon.png');
        }
      } catch { /* ignore */ }
      return '';
    }

    function isCustomIconProj(p) {
      if (!p) return false;
      if (p.hasCustomIcon === true) return true;
      const def = getDefaultIconSrc();
      return Boolean(typeof p.iconDataUrl === 'string' && p.iconDataUrl && def && p.iconDataUrl !== def);
    }

    function getPillProjectsMeta(allowProjectSelector) {
      const all = getActiveProjectsMeta();
      if (allowProjectSelector) return all;
      const gt = state.groundTruth;
      if (gt && gt.scopeMatched) {
        const hit = all.find(p =>
          (gt.matchedPort && p.port && Number(p.port) === Number(gt.matchedPort)) ||
          (gt.matchedProject && p.name && p.name.toLowerCase() === String(gt.matchedProject).toLowerCase())
        );
        if (hit) return [hit];
      }
      if (all.length === 1 && isCustomIconProj(all[0])) return [all[0]];
      return [];
    }

    function getAutoStateSnapshot() {
      return {
        version: AUTOCONTINUE_VERSION,
        adapter: adapter ? adapter.id : '',
        enabled: Boolean(state.enabled),
        status: String(state.status || 'off'),
        statusReason: String(state.statusReason || ''),
        consecutiveCount: Number(state.consecutiveCount || 0),
        maxConsecutive: normalizeTurnCap(state.maxConsecutive, DEFAULT_CONFIG.maxConsecutive),
        maxTurns: normalizeTurnCap(state.maxConsecutive, DEFAULT_CONFIG.maxConsecutive),
        autoAllow: Boolean(state.autoAllow),
        safeMode: Boolean(state.safeMode),
        shieldProfile: normalizeShieldProfile(state.shieldProfile),
        accountTemperature: String((state.accountGuard && state.accountGuard.temperature) || 'green'),
        accountLocked: Boolean(state.accountGuard && state.accountGuard.locked),
        jitterMaxSec: Number(state.jitterMaxSec || 0),
        hourlyCap: Number(state.hourlyCap || 0),
        hourlyCount: pruneHourlyActionLog(state.hourlyActionTimestamps, Date.now()).length,
        continueMode: String(state.continueMode || DEFAULT_CONFIG.continueMode),
        promptPreset: normalizePromptPreset(state.promptPreset),
        minDelaySec: Number(state.minDelaySec || 0),
        sessionWrapUpSent: Boolean(state.sessionWrapUpSent),
        boundConversationUrl: String(state.boundConversationUrl || ''),
        updatedAtMs: Date.now(),
      };
    }

    function publishAutoState() {
      if (!docRoot || !docRoot.dataset) return;
      try {
        docRoot.dataset.reboundAcState = JSON.stringify(getAutoStateSnapshot());
      } catch { /* ignore */ }
    }

    function applyExternalConfig(raw) {
      const cfg = normalizeExternalAutoConfig(raw);
      const changed = [];
      if (cfg.maxConsecutive !== undefined) {
        state.maxConsecutive = cfg.maxConsecutive;
        changed.push(`maxTurns=${formatTurnCap(cfg.maxConsecutive)}`);
      }
      if (cfg.autoAllow !== undefined) {
        state.autoAllow = cfg.autoAllow;
        changed.push(`autoAllow=${cfg.autoAllow}`);
      }
      if (cfg.continueMode !== undefined) {
        state.continueMode = cfg.continueMode;
        changed.push(`mode=${cfg.continueMode}`);
      }
      if (cfg.promptPreset !== undefined) {
        promptPresetExplicit = true;
        state.promptPreset = cfg.promptPreset;
        changed.push(`preset=${cfg.promptPreset}`);
      }
      if (cfg.minDelaySec !== undefined) {
        state.minDelaySec = cfg.minDelaySec;
        changed.push(`delay=${cfg.minDelaySec}s`);
      }
      if (cfg.safeMode !== undefined) {
        state.safeMode = cfg.safeMode;
        if (!state.safeMode) clearSafePending();
        try { localStorage.setItem(`rebound_ac_safe_mode_v1:${adapter.id}`, state.safeMode ? '1' : '0'); } catch { /* ignore */ }
        changed.push(`safe=${cfg.safeMode}`);
      }
      if (cfg.shieldProfile !== undefined) {
        state.shieldProfile = normalizeShieldProfile(cfg.shieldProfile);
        try { localStorage.setItem(`rebound_ac_shield_profile_v1:${adapter.id}`, state.shieldProfile); } catch { /* ignore */ }
        computeLocalAccountGuard(Date.now());
        changed.push(`shield=${state.shieldProfile}`);
      }
      if (cfg.jitterMaxSec !== undefined) {
        state.jitterMaxSec = cfg.jitterMaxSec;
        try { localStorage.setItem(`rebound_ac_jitter_max_v1:${adapter.id}`, String(cfg.jitterMaxSec)); } catch { /* ignore */ }
        changed.push(`jitter=${cfg.jitterMaxSec}s`);
      }
      if (cfg.hourlyCap !== undefined) {
        state.hourlyCap = cfg.hourlyCap;
        try { localStorage.setItem(`rebound_ac_hourly_cap_v1:${adapter.id}`, String(cfg.hourlyCap)); } catch { /* ignore */ }
        changed.push(`hourlyCap=${cfg.hourlyCap}`);
      }
      if (cfg.resetCounters) {
        state.consecutiveCount = 0;
        state.consecutiveRetries = 0;
        state.consecutiveSubmitFails = 0;
        state.allowCount = 0;
        state.asyncWaitStreak = 0;
      }
      if (cfg.enabled !== undefined) {
        changed.push(`auto=${cfg.enabled ? 'ON' : 'OFF'}`);
        if (cfg.enabled !== state.enabled) {
          setEnabled(cfg.enabled);
        } else if (cfg.enabled) {
          evaluatePage().catch(() => {});
        }
      }
      if (changed.length) {
        addLog('info', `Agent config: ${changed.join(', ')}`, true);
      }
      render();
      publishAutoState();
      return getAutoStateSnapshot();
    }

    function consumePendingExternalConfig(detail) {
      let payload = (detail && typeof detail === 'object') ? detail : null;
      if (!payload && docRoot && docRoot.dataset && docRoot.dataset.reboundAcPendingConfig) {
        try {
          payload = JSON.parse(docRoot.dataset.reboundAcPendingConfig);
        } catch {
          payload = null;
        }
        delete docRoot.dataset.reboundAcPendingConfig;
      }
      if (payload) {
        applyExternalConfig(payload);
      }
    }

    function requestUiConfirm(opts) {
      if (!opts || typeof opts.onConfirm !== 'function') return;
      if (state.confirmDestructive === false) {
        opts.onConfirm();
        return;
      }
      state.pendingUiConfirm = {
        title: String(opts.title || 'Confirm action?'),
        note: String(opts.note || ''),
        confirmLabel: String(opts.confirmLabel || 'Confirm'),
        danger: opts.danger !== false,
        onConfirm: opts.onConfirm,
      };
      state.drawerOpen = true;
      state.pillCollapsed = false;
      render();
    }

    function render() {
      publishAutoState();
      const dotCls = !state.enabled
        ? (state.pausedByManualStop || state.status === 'paused_manual_stop' ? 'warn' : '')
        : state.status === 'generating' || state.status === 'awaiting_response' || state.status === 'waiting' || state.status === 'allowing' || state.status === 'mcp_busy' || state.status === 'cooldown'
          ? 'busy'
          : state.status === 'stopped' || state.status === 'safe_pending' || state.status === 'composer_attachment' || state.status === 'composer_draft'
            ? 'warn'
            : 'on';
      const summary = formatPillSummary(state);
      const readiness = adapter.supportsToolBridge ? getBridgeReadiness() : null;
      const allowProjectSelector = adapter.supportsProjectSelector !== false;
      const activeProjs = allowProjectSelector ? getActiveProjectsMeta() : [];
      const pillProjs = getPillProjectsMeta(allowProjectSelector);
      const projNamesTooltip = pillProjs.length ? ` [${pillProjs.map(p => p.name).join(', ')}]` : '';
      const liveUsage = getLiveUsageQuotaSnapshot(document);
      const usagePillSuffix = liveUsage && liveUsage.pct >= (state.autoWrapUpPct || 90)
        ? ` · ${liveUsage.pct}%!`
        : (adapter.id === 'gemini' && state.geminiUsage && state.geminiUsage.pct5h != null
          ? ` · ${state.geminiUsage.pct5h}%`
          : '');
      const readinessTip = readiness
        ? `\nBridge: ${readiness.extension.label} · Projects: ${readiness.projects.label} · Thread: ${readiness.thread.label}`
        : '';
      pill.title = summary.tooltip + projNamesTooltip + (liveUsage ? ` · Quota ${liveUsage.pct}% (${liveUsage.source})` : '') + readinessTip;
      pill.classList.toggle('collapsed', Boolean(state.pillCollapsed && !state.drawerOpen));
      pill.replaceChildren();
      const grip = document.createElement('span');
      grip.className = 'pill-grip';
      grip.textContent = '\u22ee\u22ee';
      grip.title = 'Drag to reposition (double-click to reset)';
      grip.addEventListener('dblclick', ev => {
        ev.stopPropagation();
        state.pillPos = null;
        try { localStorage.removeItem(`rebound_ac_pill_pos_v1:${adapter.id}`); } catch { /* ignore */ }
        applySavedPillPosition();
      });
      if (!state.pillCollapsed || state.drawerOpen) pill.append(grip);
      const dot = document.createElement('span');
      const finalDotCls = readiness && readiness.overall === 'err'
        ? 'warn'
        : (liveUsage && liveUsage.pct >= (state.autoWrapUpPct || 90)
          ? 'warn'
          : (!state.enabled && readiness && readiness.thread.label === 'Armed' ? 'on' : dotCls));
      dot.className = 'dot ' + finalDotCls;
      pill.append(dot);
      const pillIcos = document.createElement('span');
      pillIcos.className = 'pill-icos';
      if (pillProjs.length) {
        for (const p of pillProjs.slice(0, state.pillCollapsed && !state.drawerOpen ? 1 : 3)) {
          const custom = isCustomIconProj(p);
          const img = makeIconImg(p.iconDataUrl || getDefaultIconSrc(), custom ? 'pill-ico custom' : 'pill-ico', custom ? 22 : 17, p.folder || p.name);
          if (img) pillIcos.append(img);
        }
      } else {
        const defImg = makeIconImg(getDefaultIconSrc(), 'pill-ico', 17, 'rebound-mcp');
        if (defImg) pillIcos.append(defImg);
      }
      if (pillIcos.childElementCount) pill.append(pillIcos);
      if (state.pillCollapsed && !state.drawerOpen) {
        if (readiness && readiness.overall === 'err') {
          const errMini = document.createElement('span');
          errMini.className = 'ctx-chip err';
          errMini.textContent = '!';
          pill.append(errMini);
        } else if (adapter.supportsToolBridge && state.toolBridgeContext && state.toolBridgeContext.pct > 0) {
          const ctxMini = document.createElement('span');
          ctxMini.className = `ctx-chip ${state.toolBridgeContext.level}`;
          ctxMini.textContent = `${state.toolBridgeContext.pct}%`;
          pill.append(ctxMini);
        }
      } else {
        const lbl = document.createElement('span');
        lbl.textContent = summary.label + usagePillSuffix;
        pill.append(lbl);
        if (readiness && readiness.pillChip) {
          const rPill = document.createElement('span');
          const rCls = readiness.overall === 'err'
            ? 'err'
            : readiness.overall === 'syncing'
              ? 'syncing'
              : readiness.pillChip === 'Armed'
                ? 'armed'
                : readiness.pillChip === 'Auto-arm'
                  ? 'auto-arm'
                  : 'warn';
          rPill.className = `ctx-chip ${rCls}`;
          rPill.textContent = readiness.pillChip;
          rPill.title = `${readiness.extension.detail} · ${readiness.projects.detail} · ${readiness.thread.detail}`;
          pill.append(rPill);
        }
        if (adapter.supportsToolBridge && state.toolBridgeMode === 'full_auto' && state.toolBridgeAllowWebWrites) {
          const faChip = document.createElement('span');
          faChip.className = 'ctx-chip armed';
          faChip.textContent = 'AUTO ALL';
          faChip.title = 'Full Auto active: accepting all tool calls automatically (even with Web Search)';
          pill.append(faChip);
        } else if (!state.enabled && state.safeMode) {
          const sfChip = document.createElement('span');
          sfChip.className = 'ctx-chip auto-arm';
          sfChip.textContent = 'SAFE';
          sfChip.title = 'Safe mode (Native) armed: drafts will be prefilled without auto-sending';
          pill.append(sfChip);
        } else if (!state.enabled && state.autoClickContinue) {
          const ccChip = document.createElement('span');
          ccChip.className = 'ctx-chip auto-arm';
          ccChip.textContent = 'Auto-Cont';
          ccChip.title = 'Auto-clicking "Continue" cutoff buttons automatically';
          pill.append(ccChip);
        }
        if (adapter.supportsToolBridge && state.toolBridgeContext && state.toolBridgeContext.turnCount > 0) {
          const ctxChip = document.createElement('span');
          ctxChip.className = `ctx-chip ${state.toolBridgeContext.level}`;
          ctxChip.textContent = `ctx ${state.toolBridgeContext.pct}%`;
          ctxChip.title = `Estimated context: ~${Math.round(state.toolBridgeContext.estTokens / 1000)}k / ${Math.round(state.toolBridgeContext.windowTokens / 1000)}k tokens`;
          pill.append(ctxChip);
        }
        const shieldSnapPill = computeLocalAccountGuard(Date.now());
        if (shieldSnapPill.locked) {
          const shChip = document.createElement('span');
          shChip.className = 'ctx-chip err';
          shChip.textContent = 'LOCKED';
          shChip.title = state.accountGuard.lockReason || 'Account Shield locked';
          pill.append(shChip);
        } else if (shieldSnapPill.temperature === 'red' || shieldSnapPill.temperature === 'orange') {
          const shChip = document.createElement('span');
          shChip.className = shieldSnapPill.temperature === 'red' ? 'ctx-chip err' : 'ctx-chip warn';
          shChip.textContent = shieldSnapPill.temperature === 'red' ? 'SHIELD!' : 'WARM';
          shChip.title = `Account Shield: ${shieldSnapPill.temperature.toUpperCase()} (${shieldSnapPill.count10m}/${shieldSnapPill.cap10m || '\u221e'} 10m, ${shieldSnapPill.count60m}/${shieldSnapPill.cap60m || '\u221e'} 1h)`;
          pill.append(shChip);
        }
        if (summary.shortState) {
          const tag = document.createElement('span');
          tag.className = 'state-tag';
          tag.textContent = '· ' + summary.shortState;
          pill.append(tag);
        }
      }
      if (!state.pillCollapsed || state.drawerOpen) {
      if (state.enabled) {
        if (state.queuedDraftSig) {
          const unqBtn = document.createElement('button');
          unqBtn.type = 'button';
          unqBtn.className = 'queue-mini';
          unqBtn.textContent = '× Queue';
          unqBtn.title = 'Cancel queued auto-send for your draft';
          unqBtn.addEventListener('click', ev => {
            ev.stopPropagation();
            state.queuedDraftSig = '';
            state.queuedDraftAt = 0;
            addLog('info', 'Canceled queued draft auto-send', true);
            render();
            evaluatePage().catch(() => {});
          });
          pill.append(unqBtn);
        } else if (state.status === 'composer_draft' || state.status === 'composer_attachment') {
          const isUploading = Boolean(state.lastDraftInfo && state.lastDraftInfo.uploading);
          if (!isUploading) {
            const sendPillBtn = document.createElement('button');
            sendPillBtn.type = 'button';
            sendPillBtn.className = 'send-mini';
            sendPillBtn.textContent = 'Send';
            sendPillBtn.title = 'Send your current draft now and resume Auto-Continue';
            sendPillBtn.addEventListener('click', ev => {
              ev.stopPropagation();
              sendExistingUserDraft('pill').catch(() => {});
            });
            pill.append(sendPillBtn);
          }
          if (Number(state.idleDraftRemainingSec || 0) > 0 && state.lastDraftInfo && state.lastDraftInfo.signature) {
            const cancelCdBtn = document.createElement('button');
            cancelCdBtn.type = 'button';
            cancelCdBtn.className = 'queue-mini';
            cancelCdBtn.textContent = 'Cancel';
            cancelCdBtn.title = 'Cancel the idle auto-send countdown and keep this draft locked';
            cancelCdBtn.addEventListener('click', ev => {
              ev.stopPropagation();
              const sig = (state.lastDraftInfo && state.lastDraftInfo.signature) || '';
              state.idleDraftPausedSig = sig;
              state.idleDraftSince = 0;
              state.idleDraftRemainingSec = 0;
              state.statusReason = formatDraftReason(state.lastDraftInfo);
              addLog('info', 'Canceled idle auto-send — keeping draft locked', true);
              render();
            });
            pill.append(cancelCdBtn);
          }
        }
        const stopBtn = document.createElement('button');
        stopBtn.type = 'button';
        stopBtn.className = 'stop-mini';
        stopBtn.textContent = 'STOP';
        stopBtn.title = 'Stop Auto-Continue immediately';
        stopBtn.addEventListener('click', ev => {
          ev.stopPropagation();
          stopNow('Stopped immediately by user', false);
        });
        pill.append(stopBtn);
      } else {
        const onBtn = document.createElement('button');
        onBtn.type = 'button';
        onBtn.className = 'toggle-mini';
        onBtn.textContent = 'ON';
        onBtn.title = 'Enable Auto-Continue on this tab';
        onBtn.addEventListener('click', ev => {
          ev.stopPropagation();
          setEnabled(true);
        });
        pill.append(onBtn);
      }
      const minBtn = document.createElement('button');
      minBtn.type = 'button';
      minBtn.className = 'pill-collapse-btn';
      minBtn.textContent = '\u2212';
      minBtn.title = 'Minimize pill to compact badge';
      minBtn.addEventListener('click', ev => {
        ev.stopPropagation();
        state.pillCollapsed = true;
        state.drawerOpen = false;
        try { localStorage.setItem('rebound_ac_pill_collapsed_v1', '1'); } catch { /* ignore */ }
        render();
      });
      pill.append(minBtn);
      }

      drawer.hidden = !state.drawerOpen;
      if (!state.drawerOpen) return;
      // Preserve active form input focus while the user is typing in the drawer (heartbeat / state updates).
      const activeInDrawer = shadow.activeElement;
      if (
        activeInDrawer &&
        drawer.contains(activeInDrawer) &&
        (activeInDrawer.tagName === 'TEXTAREA' || (activeInDrawer.tagName === 'INPUT' && activeInDrawer.type !== 'checkbox') || activeInDrawer.tagName === 'SELECT')
      ) {
        const liveStatus = drawer.querySelector('[data-rebound-status-line]');
        if (liveStatus) {
          liveStatus.textContent = state.statusReason
            ? `${state.statusReason} (${state.consecutiveCount}/${formatTurnCap(state.maxConsecutive)})`
            : `Status: ${state.status} (${state.consecutiveCount}/${formatTurnCap(state.maxConsecutive)})`;
        }
        return;
      }
      drawer.replaceChildren();

      const head = document.createElement('div');
      head.className = 'head';
      const title = document.createElement('div');
      title.className = 'title';
      const headProj = pillProjs.length === 1 ? pillProjs[0] : null;
      const headCustom = isCustomIconProj(headProj);
      const headSrc = headProj
        ? (headProj.iconDataUrl || getDefaultIconSrc())
        : getDefaultIconSrc();
      const headImg = makeIconImg(headSrc, headCustom ? 'pill-ico custom' : 'pill-ico', headCustom ? 22 : 17, headProj ? headProj.name : 'rebound-mcp');
      if (headImg) title.append(headImg);
      const tSpan = document.createElement('span');
      tSpan.textContent = 'Rebound';
      const tBadge = document.createElement('span');
      tBadge.className = 'badge';
      tBadge.textContent = `${adapter.label} · v${AUTOCONTINUE_VERSION}`;
      title.append(tSpan, tBadge);
      const bClose = Object.assign(document.createElement('button'), { type: 'button', className: 'btn sm', textContent: '×' });
      bClose.addEventListener('click', () => { state.drawerOpen = false; render(); });
      head.append(title, bClose);
      drawer.append(head);

      if (state.pendingUiConfirm) {
        const pc = state.pendingUiConfirm;
        const pcBox = document.createElement('div');
        pcBox.className = 'confirm-box';
        pcBox.setAttribute('data-rebound-ui-confirm', '1');
        const pcTitle = document.createElement('div');
        pcTitle.className = 'confirm-title';
        pcTitle.textContent = pc.title;
        pcBox.append(pcTitle);
        if (pc.note) {
          const pcNote = document.createElement('div');
          pcNote.className = 'muted';
          pcNote.textContent = pc.note;
          pcBox.append(pcNote);
        }
        const pcRow = document.createElement('div');
        pcRow.className = 'row';
        const bPcOk = Object.assign(document.createElement('button'), {
          type: 'button',
          className: pc.danger ? 'btn danger sm' : 'btn primary sm',
          textContent: pc.confirmLabel,
        });
        bPcOk.addEventListener('click', () => {
          const fn = pc.onConfirm;
          state.pendingUiConfirm = null;
          if (typeof fn === 'function') fn();
          else render();
        });
        const bPcCancel = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'btn sm',
          textContent: 'Cancel',
        });
        bPcCancel.addEventListener('click', () => {
          state.pendingUiConfirm = null;
          render();
        });
        pcRow.append(bPcCancel, bPcOk);
        pcBox.append(pcRow);
        drawer.append(pcBox);
      }

      // Chat-to-Agent card placed first on DeepSeek/Qwen so Bridge / Projects / Thread status is immediately visible.
      if (adapter.supportsToolBridge && typeof window !== 'undefined' && window.ReboundProtocol) {
        const tbBox = document.createElement('div');
        tbBox.className = 'card';
        tbBox.setAttribute('data-rebound-toolbridge-box', '1');
        tbBox.style.padding = '8px 10px';
        tbBox.style.gap = '7px';

        const r = readiness || getBridgeReadiness();
        const rStrip = document.createElement('div');
        rStrip.className = 'r-strip';
        rStrip.setAttribute('data-rebound-readiness-strip', '1');
        const makeReadinessChip = (k, obj) => {
          const chip = document.createElement('div');
          chip.className = `r-chip ${obj.level || 'idle'}`;
          chip.title = `${k}: ${obj.detail || obj.label}`;
          const d = document.createElement('span');
          d.className = `r-dot ${obj.level || 'idle'}`;
          const t = document.createElement('span');
          t.className = 'r-txt';
          t.textContent = obj.label;
          chip.append(d, t);
          return chip;
        };
        rStrip.append(
          makeReadinessChip('Bridge', r.extension),
          makeReadinessChip('Projects', r.projects),
          makeReadinessChip('Thread', r.thread)
        );
        tbBox.append(rStrip);

        if (state.toolBridgeExtInvalidated) {
          const ban = document.createElement('div');
          ban.className = 'r-banner';
          ban.textContent = 'Extension reloaded — refresh this tab (F5) to reconnect.';
          tbBox.append(ban);
        } else if (state.toolBridgeLastSyncError) {
          const ban = document.createElement('div');
          ban.className = 'r-banner warn';
          ban.textContent = `Sync issue: ${state.toolBridgeLastSyncError}`;
          tbBox.append(ban);
        }

        const connProjs = (state.toolBridgeProjects || []).filter(p => p && p.enabled !== false && p.connected);
        const selProjs = getSelectedToolBridgeProjects();
        if (connProjs.length) {
          const pStrip = document.createElement('div');
          pStrip.className = 'proj-strip';
          const selSet = new Set(selProjs.map(p => p.id));
          for (const p of connProjs) {
            const isSel = selSet.has(p.id);
            const chip = document.createElement('button');
            chip.type = 'button';
            chip.className = `proj-chip${isSel ? ' active' : ''}`;
            chip.title = `${p.folder || p.name} (toggle in preamble)`;
            const chk = document.createElement('span');
            chk.textContent = isSel ? '\u2611' : '\u2610';
            const nm = document.createElement('span');
            nm.className = 'proj-chip-name';
            nm.textContent = p.name;
            chip.append(chk, nm);
            chip.addEventListener('click', ev => {
              ev.stopPropagation();
              const next = new Set(selSet);
              if (next.has(p.id)) next.delete(p.id);
              else next.add(p.id);
              state.toolBridgeSelectedIds = next.size === connProjs.length ? null : [...next];
              saveSelectedToolBridgeIds();
              render();
            });
            pStrip.append(chip);
          }
          tbBox.append(pStrip);
        }

        if (state.pendingToolCalls && Array.isArray(state.pendingToolCalls.calls)) {
          const pInfo = state.pendingToolCalls;
          const pRow = document.createElement('div');
          pRow.className = 'row';
          const pLbl = document.createElement('span');
          pLbl.className = 'muted';
          pLbl.textContent = `${pInfo.calls.length} call(s) waiting${pInfo.fromThought ? ' (from thought)' : (pInfo.webToolsActive ? ' (web search ON)' : '')}`;
          const bApplyLocal = Object.assign(document.createElement('button'), {
            type: 'button',
            className: 'btn sm' + (pInfo.effectiveMode === 'local_only' ? ' primary' : ''),
            textContent: 'Apply Locally (0 reply)',
            title: 'Run locally on disk without sending any <rebound_results> message back to this chat',
          });
          bApplyLocal.addEventListener('click', () => applyPendingToolCallsLocally(pInfo));
          const bApprove = Object.assign(document.createElement('button'), { type: 'button', className: 'btn sm primary', textContent: 'Approve & Run' });
          bApprove.addEventListener('click', () => approvePendingToolCalls(pInfo));
          const bAcceptAll = Object.assign(document.createElement('button'), {
            type: 'button',
            className: 'btn sm',
            textContent: 'Accept all',
            title: 'Enable Full Auto (even with Web Search) and run all tool calls automatically',
          });
          bAcceptAll.setAttribute('data-rebound-accept-all-btn', '1');
          bAcceptAll.addEventListener('click', () => {
            state.toolBridgeMode = 'full_auto';
            state.toolBridgeAllowWebWrites = true;
            try {
              localStorage.setItem(`rebound_chat_mode_v1:${adapter.id}`, 'full_auto');
              localStorage.setItem(`rebound_chat_allow_web_writes_v1:${adapter.id}`, '1');
            } catch { /* ignore */ }
            sendToolBridgeMsg({ type: 'SET_SETTINGS', patch: { mode: 'full_auto', allowWebWrites: true }, persist: false }).catch(() => {});
            addLog('info', 'Full Auto (Accept all) enabled', true);
            approvePendingToolCalls(pInfo);
          });
          const bReject = Object.assign(document.createElement('button'), { type: 'button', className: 'btn sm', textContent: 'Reject' });
          bReject.addEventListener('click', () => {
            requestUiConfirm({
              title: `Reject ${pInfo.calls.length} pending tool call(s)?`,
              note: 'The assistant will not receive tool results for this turn.',
              confirmLabel: 'Reject',
              danger: true,
              onConfirm: () => rejectPendingToolCalls(pInfo),
            });
          });
          if (pInfo.effectiveMode === 'local_only') {
            pRow.append(pLbl, bApplyLocal, bReject);
          } else {
            pRow.append(pLbl, bApprove, bApplyLocal, bAcceptAll, bReject);
          }
          tbBox.append(pRow);
        }

        const tbModeRow = document.createElement('div');
        tbModeRow.className = 'tb-mode-row';
        const tbModeSeg = document.createElement('div');
        tbModeSeg.className = 'seg-modes';
        for (const [mVal, mLbl] of [['full_auto', 'Full Auto'], ['read_auto', 'Read Auto'], ['manual', 'Manual'], ['local_only', 'Local 1-Shot']]) {
          const mb = document.createElement('button');
          mb.type = 'button';
          mb.className = 'seg-mode-btn' + (state.toolBridgeMode === mVal ? ' active' : '');
          mb.textContent = mLbl;
          mb.addEventListener('click', ev => {
            ev.stopPropagation();
            state.toolBridgeMode = mVal;
            try { localStorage.setItem(`rebound_chat_mode_v1:${adapter.id}`, mVal); } catch { /* ignore */ }
            sendToolBridgeMsg({
              type: 'SET_SETTINGS',
              patch: { mode: mVal, allowWebWrites: Boolean(state.toolBridgeAllowWebWrites) },
              persist: false,
            }).catch(() => {});
            if (mVal === 'full_auto' && state.pendingToolCalls) {
              const pInfoNow = state.pendingToolCalls;
              if (!pInfoNow.fromThought && (!pInfoNow.webToolsActive || state.toolBridgeAllowWebWrites)) {
                approvePendingToolCalls(pInfoNow);
                return;
              }
            }
            render();
          });
          tbModeSeg.append(mb);
        }
        tbModeRow.append(tbModeSeg);
        tbBox.append(tbModeRow);

        const webAutoRow = document.createElement('div');
        webAutoRow.className = 'row';
        const webAutoLbl = document.createElement('label');
        webAutoLbl.style.display = 'inline-flex';
        webAutoLbl.style.alignItems = 'center';
        webAutoLbl.style.gap = '6px';
        webAutoLbl.style.cursor = 'pointer';
        webAutoLbl.title = 'Run all tool calls automatically without confirmation, even when Web Search is ON';
        const webAutoCb = Object.assign(document.createElement('input'), {
          type: 'checkbox',
          checked: Boolean(state.toolBridgeMode === 'full_auto' && state.toolBridgeAllowWebWrites),
        });
        webAutoCb.setAttribute('data-rebound-allow-web-writes', '1');
        webAutoCb.addEventListener('change', () => {
          state.toolBridgeAllowWebWrites = webAutoCb.checked;
          if (webAutoCb.checked && state.toolBridgeMode !== 'full_auto') {
            state.toolBridgeMode = 'full_auto';
            try { localStorage.setItem(`rebound_chat_mode_v1:${adapter.id}`, 'full_auto'); } catch { /* ignore */ }
          }
          try { localStorage.setItem(`rebound_chat_allow_web_writes_v1:${adapter.id}`, state.toolBridgeAllowWebWrites ? '1' : '0'); } catch { /* ignore */ }
          sendToolBridgeMsg({
            type: 'SET_SETTINGS',
            patch: { mode: state.toolBridgeMode, allowWebWrites: Boolean(state.toolBridgeAllowWebWrites) },
            persist: false,
          }).catch(() => {});
          addLog('info', state.toolBridgeAllowWebWrites ? 'Full Auto: accept all tools (incl. Web Search) ON' : 'Web Search write confirmation guard ON', true);
          if (state.toolBridgeAllowWebWrites && state.toolBridgeMode === 'full_auto' && state.pendingToolCalls && !state.pendingToolCalls.fromThought) {
            approvePendingToolCalls(state.pendingToolCalls);
            return;
          }
          render();
        });
        const webAutoTxt = document.createElement('span');
        webAutoTxt.className = 'muted';
        webAutoTxt.textContent = 'Accept all (incl. Web Search)';
        webAutoLbl.append(webAutoCb, webAutoTxt);
        webAutoRow.append(webAutoLbl);
        tbBox.append(webAutoRow);

        const tbActions = document.createElement('div');
        tbActions.className = 'tb-actions-row';
        const bInject = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'btn sm primary',
          textContent: r.thread.label === 'Armed' ? 'Re-arm' : 'Arm Now',
        });
        bInject.title = r.thread.label === 'Armed'
          ? 'Re-inject compact preamble into this thread'
          : 'Inject compact preamble into this thread now';
        bInject.disabled = state.toolBridgeSyncing || state.toolBridgeExtInvalidated;
        bInject.addEventListener('click', async () => {
          await refreshToolBridgeState(false);
          const pre = buildActiveCompactPreamble();
          if (!pre) {
            addLog('stop', state.toolBridgeExtInvalidated ? 'Extension reloaded — press F5' : 'No connected project selected', false);
            return;
          }
          const sel = getSelectedToolBridgeProjects();
          const res = await adapter.submitPrompt(document, pre, { allowNonEmpty: false });
          if (res && res.ok) {
            state.toolBridgeArmed = true;
            state.toolBridgeArmedProjects = sel.map(p => p.name).filter(Boolean);
            state.toolBridgeArmedAtMs = Date.now();
            addLog('info', `Armed thread (${state.toolBridgeArmedProjects.join(', ')})`, true);
            setTimeout(() => { runChatDomEnhancement(); render(); }, 600);
          } else {
            addLog('stop', (res && res.reason) || 'Inject failed', false);
          }
          render();
        });
        const bPack = Object.assign(document.createElement('button'), { type: 'button', className: 'btn sm', textContent: 'Pack 1-Shot' });
        bPack.title = 'Build 1-shot DeepThink context pack in composer (0 auto-replies; model can put <rebound_call> in thought or reply)';
        bPack.disabled = state.toolBridgeExtInvalidated;
        bPack.addEventListener('click', () => { runOneShotContextPack(null, null).catch(() => {}); });
        const bHandoff = Object.assign(document.createElement('button'), { type: 'button', className: 'btn sm', textContent: '/handoff' });
        bHandoff.title = 'Open a fresh armed chat with plan + git state';
        bHandoff.disabled = state.toolBridgeExtInvalidated;
        bHandoff.addEventListener('click', () => { runChatHandoff().catch(() => {}); });
        const bSyncTb = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'btn sm',
          textContent: state.toolBridgeSyncing ? 'Syncing\u2026' : 'Sync',
        });
        bSyncTb.title = 'Refresh MCP projects and @file index';
        bSyncTb.disabled = state.toolBridgeSyncing;
        bSyncTb.addEventListener('click', () => {
          refreshToolBridgeState(true).catch(() => {});
          fetchToolBridgeProjectFiles(true).catch(() => {});
        });
        const syncMeta = document.createElement('span');
        syncMeta.className = 'sync-meta';
        syncMeta.textContent = state.toolBridgeSyncing
          ? '...'
          : (state.toolBridgeLastSyncAt ? formatShortClock(state.toolBridgeLastSyncAt) : '');
        tbActions.append(bInject, bPack, bHandoff, bSyncTb, syncMeta);
        tbBox.append(tbActions);

        const ctxInfo = state.toolBridgeContext || { pct: 0, estTokens: 0, windowTokens: 128000, level: 'ok' };
        const ctxRow = document.createElement('div');
        ctxRow.className = 'row';
        const ctxLbl = document.createElement('span');
        ctxLbl.className = 'muted';
        const cacheSz = chatFileCache ? chatFileCache.size() : 0;
        ctxLbl.textContent = `Ctx ~${ctxInfo.pct}% (${Math.round((ctxInfo.estTokens || 0) / 1000)}k/${Math.round((ctxInfo.windowTokens || 128000) / 1000)}k)${cacheSz ? ` · ${cacheSz} cache` : ''}`;
        const budgetSel = document.createElement('select');
        budgetSel.title = 'Max size per <rebound_results> reply';
        const presets = (CA && Array.isArray(CA.CHAT_BUDGET_PRESETS)) ? CA.CHAT_BUDGET_PRESETS : [{ value: 28000, label: '28 KB' }];
        for (const pr of presets) {
          const opt = new Option(pr.label, String(pr.value), false, Number(state.toolBridgeResultBudgetChars) === pr.value);
          budgetSel.append(opt);
        }
        budgetSel.addEventListener('change', () => {
          state.toolBridgeResultBudgetChars = Number(budgetSel.value) || 28000;
          try { localStorage.setItem(`rebound_chat_budget_v1:${adapter.id}`, String(state.toolBridgeResultBudgetChars)); } catch { /* ignore */ }
          addLog('info', `Result budget: ${Math.round(state.toolBridgeResultBudgetChars / 1000)} KB`, true);
          render();
        });
        ctxRow.append(ctxLbl, budgetSel);
        tbBox.append(ctxRow);

        const meter = document.createElement('div');
        meter.className = 'ctx-meter';
        const mFill = document.createElement('div');
        mFill.className = `ctx-meter-fill ${ctxInfo.level || 'ok'}`;
        mFill.style.width = `${Math.max(2, Math.min(100, Number(ctxInfo.pct || 0)))}%`;
        meter.append(mFill);
        tbBox.append(meter);

        const armRow = document.createElement('div');
        armRow.className = 'row';
        const armLbl = document.createElement('label');
        armLbl.style.display = 'inline-flex';
        armLbl.style.alignItems = 'center';
        armLbl.style.gap = '6px';
        armLbl.style.cursor = 'pointer';
        armLbl.title = 'Prepend compact ~600-token preamble automatically on the 1st message of a blank chat';
        const armCb = Object.assign(document.createElement('input'), { type: 'checkbox', checked: Boolean(state.toolBridgeAutoArm) });
        armCb.addEventListener('change', () => {
          state.toolBridgeAutoArm = armCb.checked;
          try { localStorage.setItem(`rebound_chat_auto_arm_v1:${adapter.id}`, state.toolBridgeAutoArm ? '1' : '0'); } catch { /* ignore */ }
          render();
        });
        const armTxt = document.createElement('span');
        armTxt.className = 'muted';
        armTxt.textContent = 'Auto-arm 1st message';
        armLbl.append(armCb, armTxt);
        armRow.append(armLbl);
        tbBox.append(armRow);
        drawer.append(tbBox);
      }

      const ctrl = document.createElement('div');
      ctrl.className = 'card';
      const togRow = document.createElement('div');
      togRow.className = 'row';
      const togLbl = document.createElement('label');
      togLbl.style.display = 'inline-flex';
      togLbl.style.alignItems = 'center';
      togLbl.style.gap = '7px';
      togLbl.style.cursor = 'pointer';
      const togCb = Object.assign(document.createElement('input'), { type: 'checkbox', checked: state.enabled });
      togCb.addEventListener('change', () => setEnabled(togCb.checked));
      const togTxt = document.createElement('strong');
      togTxt.textContent = state.enabled ? 'Auto-Continue ON' : 'Auto-Continue OFF';
      togLbl.append(togCb, togTxt);
      togRow.append(togLbl);
      if (state.enabled) {
        const bStop = Object.assign(document.createElement('button'), { type: 'button', className: 'btn danger sm', textContent: 'STOP' });
        bStop.addEventListener('click', () => stopNow('Stopped immediately by user', false));
        togRow.append(bStop);
      }
      ctrl.append(togRow);

      const autoContBtnRow = document.createElement('div');
      autoContBtnRow.className = 'row';
      const autoContBtnLbl = document.createElement('label');
      autoContBtnLbl.style.display = 'inline-flex';
      autoContBtnLbl.style.alignItems = 'center';
      autoContBtnLbl.style.gap = '7px';
      autoContBtnLbl.style.cursor = 'pointer';
      autoContBtnLbl.title = 'Automatically click "Continue" / "Continuer" when a reply is cut off (works even when Auto-Continue is OFF)';
      const autoContBtnCb = Object.assign(document.createElement('input'), {
        type: 'checkbox',
        checked: Boolean(state.autoClickContinue),
      });
      autoContBtnCb.setAttribute('data-rebound-autoclick-continue', '1');
      autoContBtnCb.addEventListener('change', () => {
        state.autoClickContinue = autoContBtnCb.checked;
        try { localStorage.setItem(`rebound_ac_autoclick_continue_v1:${adapter.id}`, state.autoClickContinue ? '1' : '0'); } catch { /* ignore */ }
        addLog('info', state.autoClickContinue ? 'Auto-click "Continue" button ON' : 'Auto-click "Continue" button OFF', true);
        if (state.autoClickContinue && !state.enabled) tryStandaloneAutoClickContinue();
        render();
      });
      const autoContBtnTxt = document.createElement('span');
      autoContBtnTxt.className = 'muted';
      autoContBtnTxt.textContent = 'Auto-click "Continue" button';
      autoContBtnLbl.append(autoContBtnCb, autoContBtnTxt);
      const autoContBtnCnt = document.createElement('span');
      autoContBtnCnt.className = 'muted';
      autoContBtnCnt.textContent = state.continueClickCount ? `${state.continueClickCount} ok` : '';
      autoContBtnRow.append(autoContBtnLbl, autoContBtnCnt);
      ctrl.append(autoContBtnRow);

      const safeModeRow = document.createElement('div');
      safeModeRow.className = 'row';
      const safeModeLbl = document.createElement('label');
      safeModeLbl.style.display = 'inline-flex';
      safeModeLbl.style.alignItems = 'center';
      safeModeLbl.style.gap = '7px';
      safeModeLbl.style.cursor = 'pointer';
      safeModeLbl.title = 'Semi-automatic Native mode: prefills drafts without sending, highlights the real native button for a human click (isTrusted), pauses on Allow / Continue / Retry, and sends a desktop notification.';
      const safeModeCb = Object.assign(document.createElement('input'), {
        type: 'checkbox',
        checked: Boolean(state.safeMode),
      });
      safeModeCb.setAttribute('data-rebound-safe-mode', '1');
      safeModeCb.addEventListener('change', () => {
        state.safeMode = safeModeCb.checked;
        if (!state.safeMode) clearSafePending();
        try { localStorage.setItem(`rebound_ac_safe_mode_v1:${adapter.id}`, state.safeMode ? '1' : '0'); } catch { /* ignore */ }
        addLog('info', state.safeMode ? 'Safe mode (Native) ON — human click required' : 'Safe mode (Native) OFF — full auto resumed', true);
        if (state.enabled) evaluatePage().catch(() => {});
        render();
      });
      const safeModeTxt = document.createElement('span');
      safeModeTxt.className = 'muted';
      safeModeTxt.textContent = 'Safe mode (Native human click)';
      safeModeLbl.append(safeModeCb, safeModeTxt);
      const safeHourlyNow = pruneHourlyActionLog(state.hourlyActionTimestamps, Date.now()).length;
      const safeMeta = document.createElement('span');
      safeMeta.className = 'muted';
      safeMeta.textContent = state.hourlyCap > 0 ? `${safeHourlyNow}/${state.hourlyCap}/h` : (safeHourlyNow ? `${safeHourlyNow}/h` : '');
      safeModeRow.append(safeModeLbl, safeMeta);
      ctrl.append(safeModeRow);

      // Account Shield temperature indicator, preset selector & lock/escalation actions
      const shieldInfo = computeLocalAccountGuard(Date.now());
      const shieldBox = document.createElement('div');
      shieldBox.setAttribute('data-rebound-shield-box', '1');
      shieldBox.style.display = 'flex';
      shieldBox.style.flexDirection = 'column';
      shieldBox.style.gap = '5px';
      shieldBox.style.padding = '6px 8px';
      shieldBox.style.borderRadius = '8px';
      shieldBox.style.background = 'rgba(15, 23, 42, 0.55)';
      shieldBox.style.border = shieldInfo.locked || shieldInfo.temperature === 'red'
        ? '1px solid rgba(239, 68, 68, 0.55)'
        : shieldInfo.temperature === 'orange'
          ? '1px solid rgba(245, 158, 11, 0.45)'
          : '1px solid rgba(148, 163, 184, 0.18)';

      const shieldTop = document.createElement('div');
      shieldTop.className = 'row';
      const shLeft = document.createElement('span');
      shLeft.style.display = 'inline-flex';
      shLeft.style.alignItems = 'center';
      shLeft.style.gap = '6px';
      const shDot = document.createElement('span');
      shDot.style.width = '8px';
      shDot.style.height = '8px';
      shDot.style.borderRadius = '999px';
      shDot.style.display = 'inline-block';
      shDot.style.background = shieldInfo.locked || shieldInfo.temperature === 'red'
        ? '#ef4444'
        : shieldInfo.temperature === 'orange'
          ? '#f97316'
          : shieldInfo.temperature === 'yellow'
            ? '#eab308'
            : '#22c55e';
      const shLbl = document.createElement('span');
      shLbl.className = 'muted';
      shLbl.setAttribute('data-rebound-shield-status', '1');
      const cap60Lbl = shieldInfo.cap60m > 0 ? `${shieldInfo.count60m}/${shieldInfo.cap60m}/h` : `${shieldInfo.count60m}/h`;
      const cap10Lbl = shieldInfo.cap10m > 0 ? ` · ${shieldInfo.count10m}/${shieldInfo.cap10m}/10m` : '';
      shLbl.textContent = shieldInfo.locked
        ? `Shield: LOCKED (${formatCountdownCompact(shieldInfo.lockRemainingSec)})`
        : `Shield: ${shieldInfo.temperature.toUpperCase()} (${cap60Lbl}${cap10Lbl})`;
      shLeft.append(shDot, shLbl);

      const shPresetSeg = document.createElement('div');
      shPresetSeg.style.display = 'inline-flex';
      shPresetSeg.style.gap = '3px';
      for (const [pVal, pLbl] of [['cautious', 'Cautious'], ['balanced', 'Balanced'], ['free', 'Free']]) {
        const pb = document.createElement('button');
        pb.type = 'button';
        pb.className = state.shieldProfile === pVal ? 'btn sm primary' : 'btn sm';
        pb.textContent = pLbl;
        pb.style.padding = '2px 6px';
        pb.style.fontSize = '10px';
        pb.setAttribute('data-rebound-shield-preset', pVal);
        pb.addEventListener('click', ev => {
          ev.stopPropagation();
          state.shieldProfile = pVal;
          try { localStorage.setItem(`rebound_ac_shield_profile_v1:${adapter.id}`, pVal); } catch { /* ignore */ }
          computeLocalAccountGuard(Date.now());
          addLog('info', `Account Shield preset: ${pLbl}`, true);
          render();
        });
        shPresetSeg.append(pb);
      }
      shieldTop.append(shLeft, shPresetSeg);
      shieldBox.append(shieldTop);

      if (shieldInfo.locked) {
        const lockRow = document.createElement('div');
        lockRow.className = 'row';
        const lockTxt = document.createElement('span');
        lockTxt.className = 'muted';
        lockTxt.style.color = '#fca5a5';
        lockTxt.textContent = state.accountGuard.lockReason || 'Critical account risk detected';
        const bUnlock = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'btn sm',
          textContent: 'Unlock',
          title: 'Manually clear Account Shield lock after verifying account safety',
        });
        bUnlock.setAttribute('data-rebound-shield-unlock', '1');
        bUnlock.addEventListener('click', () => unlockAccountGuardManual());
        lockRow.append(lockTxt, bUnlock);
        shieldBox.append(lockRow);
      } else if ((shieldInfo.temperature === 'orange' || shieldInfo.temperature === 'red') && !state.safeMode) {
        const escRow = document.createElement('div');
        escRow.className = 'row';
        const escTxt = document.createElement('span');
        escTxt.className = 'muted';
        escTxt.textContent = shieldInfo.throttle30m > 0
          ? `${shieldInfo.throttle30m} anti-flood warning(s) in 30m`
          : 'High message rate — Safe mode recommended';
        const bGoSafe = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'btn sm primary',
          textContent: 'Go Safe',
          title: 'Switch to Safe mode (human click) to reduce ban risk',
        });
        bGoSafe.addEventListener('click', () => {
          state.safeMode = true;
          try { localStorage.setItem(`rebound_ac_safe_mode_v1:${adapter.id}`, '1'); } catch { /* ignore */ }
          addLog('info', 'Account Shield: switched to Safe mode (human click)', true);
          render();
        });
        escRow.append(escTxt, bGoSafe);
        shieldBox.append(escRow);
      }
      ctrl.append(shieldBox);

      if (state.safePending) {
        const spBanner = document.createElement('div');
        spBanner.className = 'r-banner warn';
        spBanner.setAttribute('data-rebound-safe-banner', '1');
        spBanner.style.display = 'flex';
        spBanner.style.alignItems = 'center';
        spBanner.style.justifyContent = 'space-between';
        spBanner.style.gap = '6px';
        const spMsg = document.createElement('span');
        spMsg.textContent = state.safePending.kind === 'prefill_draft'
          ? `Draft ready — click native "${state.safePending.buttonLabel || 'Send'}"`
          : state.safePending.kind === 'pause_only'
            ? 'Attachment pending — review manually'
            : `Paused — click native "${state.safePending.buttonLabel || state.safePending.buttonKind}"`;
        const spDismiss = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'btn sm',
          textContent: 'Dismiss',
        });
        spDismiss.setAttribute('data-rebound-safe-dismiss', '1');
        spDismiss.addEventListener('click', () => {
          clearSafePending({ markSeen: true });
          state.status = state.enabled ? 'watching' : 'off';
          state.statusReason = 'Safe prompt dismissed';
          render();
        });
        spBanner.append(spMsg, spDismiss);
        ctrl.append(spBanner);
      }

      if (adapter.supportsAllowPrompts !== false) {
      const allowRow = document.createElement('div');
      allowRow.className = 'row';
      const allowLbl = document.createElement('label');
      allowLbl.style.display = 'inline-flex';
      allowLbl.style.alignItems = 'center';
      allowLbl.style.gap = '7px';
      allowLbl.style.cursor = 'pointer';
      const allowCb = Object.assign(document.createElement('input'), { type: 'checkbox', checked: state.autoAllow });
      allowCb.addEventListener('change', () => {
        state.autoAllow = allowCb.checked;
        if (!state.autoAllow && allowTimer) {
          clearTimeout(allowTimer);
          allowTimer = null;
        }
        addLog('info', state.autoAllow ? 'Auto-accept Allow / Autoriser ON' : 'Auto-accept Allow / Autoriser OFF', true);
        if (state.enabled && state.autoAllow) evaluatePage().catch(() => {});
        render();
      });
      const allowTxt = document.createElement('span');
      allowTxt.className = 'muted';
      const allowOptsNow = getAllowButtonOpts();
      allowTxt.textContent = 'Auto-accept prompts';
      allowLbl.title = allowOptsNow.preferAlwaysAllow
        ? 'Full Trust: clicks Always allow on tool approval prompts'
        : 'Prefers Allow once on tool approval prompts';
      allowLbl.append(allowCb, allowTxt);
      const allowCnt = document.createElement('span');
      allowCnt.className = 'muted';
      allowCnt.textContent = state.allowCount ? `${state.allowCount} ok` : '';
      allowRow.append(allowLbl, allowCnt);
      ctrl.append(allowRow);
      }

      const attachRow = document.createElement('div');
      attachRow.className = 'row';
      const attachLbl = document.createElement('label');
      attachLbl.style.display = 'inline-flex';
      attachLbl.style.alignItems = 'center';
      attachLbl.style.gap = '7px';
      attachLbl.style.cursor = 'pointer';
      const attachCb = Object.assign(document.createElement('input'), { type: 'checkbox', checked: state.autoAttach !== false });
      attachCb.addEventListener('change', () => {
        state.autoAttach = attachCb.checked;
        addLog('info', state.autoAttach ? 'Auto-attach MCP files ON' : 'Auto-attach MCP files OFF', true);
        if (state.enabled && state.autoAttach) evaluatePage().catch(() => {});
        render();
      });
      const attachTxt = document.createElement('span');
      attachTxt.className = 'muted';
      attachTxt.textContent = 'Auto-attach files';
      attachLbl.title = 'Auto-attach queued MCP files & [REBOUND_ATTACH] directives';
      attachLbl.append(attachCb, attachTxt);
      const pendingAttCount = collectPendingAttachments(state.groundTruth, consumedAttachmentIds).ids.length;
      const attachCnt = document.createElement('span');
      attachCnt.className = 'muted';
      attachCnt.textContent = pendingAttCount ? `${pendingAttCount} queued` : '';
      attachRow.append(attachLbl, attachCnt);
      if (!adapter.supportsToolBridge) ctrl.append(attachRow);

      const autoDraftRow = document.createElement('div');
      autoDraftRow.className = 'row';
      const autoDraftLbl = document.createElement('label');
      autoDraftLbl.style.display = 'inline-flex';
      autoDraftLbl.style.alignItems = 'center';
      autoDraftLbl.style.gap = '7px';
      autoDraftLbl.style.cursor = 'pointer';
      const autoDraftCb = Object.assign(document.createElement('input'), {
        type: 'checkbox',
        checked: Boolean(state.autoSendIdleDraft),
      });
      autoDraftCb.addEventListener('change', () => {
        state.autoSendIdleDraft = autoDraftCb.checked;
        state.idleDraftSince = 0;
        state.idleDraftRemainingSec = 0;
        state.idleDraftPausedSig = '';
        try { localStorage.setItem('rebound_ac_autosend_draft_v1', state.autoSendIdleDraft ? '1' : '0'); } catch { /* ignore */ }
        addLog('info', state.autoSendIdleDraft ? `Auto-send idle draft ON (${state.idleDraftDelaySec || 10}s)` : 'Auto-send idle draft OFF', true);
        if (state.enabled) evaluatePage().catch(() => {});
        render();
      });
      const autoDraftTxt = document.createElement('span');
      autoDraftTxt.className = 'muted';
      autoDraftTxt.textContent = 'Auto-send draft (s)';
      autoDraftLbl.title = 'When enabled (default), an idle draft (text and/or attachment) in the composer auto-sends alone after the configured pause once typing stops (cancellable via Cancel / Keep draft). Pressing Enter while streaming queues it for immediate send on turn end.';
      autoDraftLbl.append(autoDraftCb, autoDraftTxt);
      const autoDraftDelayInp = Object.assign(document.createElement('input'), {
        type: 'number',
        min: '3',
        max: '120',
        value: String(state.idleDraftDelaySec || DEFAULT_CONFIG.idleDraftDelaySec),
        title: 'Seconds of typing pause before auto-sending an idle draft (3-120s)',
      });
      autoDraftDelayInp.addEventListener('change', () => {
        const v = Math.max(3, Math.min(120, parseInt(autoDraftDelayInp.value, 10) || DEFAULT_CONFIG.idleDraftDelaySec));
        state.idleDraftDelaySec = v;
        autoDraftDelayInp.value = String(v);
        try { localStorage.setItem('rebound_ac_idle_draft_delay_v1', String(v)); } catch { /* ignore */ }
        render();
      });
      autoDraftRow.append(autoDraftLbl, autoDraftDelayInp);
      if (!adapter.supportsToolBridge) ctrl.append(autoDraftRow);

      const statusLine = document.createElement('div');
      statusLine.className = 'muted';
      statusLine.setAttribute('data-rebound-status-line', '1');
      statusLine.textContent = state.statusReason
        ? `${state.statusReason} (${state.consecutiveCount}/${formatTurnCap(state.maxConsecutive)})`
        : `Status: ${state.status} (${state.consecutiveCount}/${formatTurnCap(state.maxConsecutive)})`;
      ctrl.append(statusLine);

      if (state.enabled && state.queuedDraftSig) {
        const qRow = document.createElement('div');
        qRow.className = 'row';
        qRow.setAttribute('data-rebound-queued-diag', '1');
        const qTxt = document.createElement('span');
        qTxt.className = 'muted';
        const qPrev = state.lastDraftInfo && state.lastDraftInfo.preview ? state.lastDraftInfo.preview : 'text';
        qTxt.textContent = `Queued draft (sends on turn end): "${qPrev}"`;
        const bCancelQ = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'btn sm',
          textContent: 'Cancel queue',
          title: 'Keep this draft in the composer without sending it automatically when the turn ends',
        });
        bCancelQ.addEventListener('click', () => {
          state.queuedDraftSig = '';
          state.queuedDraftAt = 0;
          addLog('info', 'Canceled queued draft auto-send', true);
          render();
          evaluatePage().catch(() => {});
        });
        qRow.append(qTxt, bCancelQ);
        ctrl.append(qRow);
      }

      if (state.enabled && (state.status === 'composer_draft' || state.status === 'composer_attachment')) {
        const drRow = document.createElement('div');
        drRow.className = 'row';
        drRow.setAttribute('data-rebound-draft-diag', '1');
        const drTxt = document.createElement('span');
        drTxt.className = 'muted';
        const dInfo = state.lastDraftInfo;
        drTxt.textContent = dInfo && dInfo.hasDraft
          ? (state.idleDraftRemainingSec > 0
            ? `Auto-send in ${state.idleDraftRemainingSec}s: "${dInfo.preview || 'draft'}"`
            : (dInfo.kind === 'attachment'
              ? `Draft lock: ${dInfo.source}${dInfo.preview ? ` (${dInfo.preview})` : ''}`
              : `Draft lock: "${dInfo.preview || 'draft'}"`))
          : 'Draft lock active';
        const bSendDraft = (dInfo && dInfo.hasDraft && !dInfo.uploading) ? Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'btn primary sm',
          textContent: 'Send draft',
          title: 'Send your current draft in the composer now and resume Auto-Continue',
        }) : null;
        if (bSendDraft) {
          bSendDraft.addEventListener('click', () => {
            sendExistingUserDraft('drawer').catch(() => {});
          });
        }
        const bKeepDraft = (dInfo && dInfo.hasDraft && state.idleDraftRemainingSec > 0) ? Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'btn sm',
          textContent: 'Keep draft',
          title: 'Cancel the idle auto-send countdown and keep this draft locked',
        }) : null;
        if (bKeepDraft) {
          bKeepDraft.addEventListener('click', () => {
            state.idleDraftPausedSig = dInfo.signature || '';
            state.idleDraftSince = 0;
            state.idleDraftRemainingSec = 0;
            addLog('info', 'Paused idle auto-send for current draft', true);
            render();
          });
        }
        const bDismissDraft = Object.assign(document.createElement('button'), {
          type: 'button',
          className: bSendDraft ? 'btn sm' : 'btn primary sm',
          textContent: 'Ignore & continue',
          title: 'Dismiss this detected draft once and resume Auto-Continue immediately',
        });
        bDismissDraft.addEventListener('click', () => {
          requestUiConfirm({
            title: 'Ignore this draft and continue?',
            note: 'Auto-Continue will resume right away without waiting for this composer draft.',
            confirmLabel: 'Ignore & continue',
            danger: false,
            onConfirm: () => {
              const curInfo = inspectLiveDraft(false);
              if (curInfo && curInfo.signature) {
                state.dismissedDraftSig = curInfo.signature;
              } else if (state.lastDraftInfo && state.lastDraftInfo.signature) {
                state.dismissedDraftSig = state.lastDraftInfo.signature;
              }
              state.composerDraftArmed = false;
              state.queuedDraftSig = '';
              state.queuedDraftAt = 0;
              state.idleDraftSince = 0;
              state.idleDraftRemainingSec = 0;
              state.lastDraftInfo = null;
              state.status = 'watching';
              state.statusReason = 'Draft ignored — resuming...';
              addLog('info', 'User dismissed Draft lock — resuming', true);
              render();
              evaluatePage().catch(() => {});
            },
          });
        });
        if (bSendDraft && bKeepDraft) drRow.append(drTxt, bSendDraft, bKeepDraft, bDismissDraft);
        else if (bSendDraft) drRow.append(drTxt, bSendDraft, bDismissDraft);
        else drRow.append(drTxt, bDismissDraft);
        ctrl.append(drRow);
      }

      if (state.status === 'cooldown' && state.delayUntil > Date.now()) {
        const cdRow = document.createElement('div');
        cdRow.className = 'row';
        const cdTxt = document.createElement('span');
        cdTxt.className = 'muted';
        const rem = Math.max(1, Math.ceil((state.delayUntil - Date.now()) / 1000));
        cdTxt.textContent = state.delayIsRateLimit
          ? (state.delayResetLabel
            ? `Rate limit · resets at ${state.delayResetLabel} (${formatCountdownCompact(rem)} left)`
            : `Rate limit active (${formatCountdownCompact(rem)} left)`)
          : `Smart delay active (${formatCountdownCompact(rem)} left)`;
        const bSkipDelay = Object.assign(document.createElement('button'), { type: 'button', className: 'btn primary sm', textContent: state.delayIsRateLimit ? 'Retry now' : 'Continue now' });
        bSkipDelay.addEventListener('click', () => {
          const key = state.delayTurnKey || '__skipped__';
          // The notice still on screen is the one just waited for, not a second one.
          if (state.delayIsFrequencyThrottle) waitedThrottleKey = state.delayTurnKey || '__throttled__';
          clearDelayState();
          waitedTurnKey = key;
          actAfterSettle().catch(() => {});
        });
        cdRow.append(cdTxt, bSkipDelay);
        ctrl.append(cdRow);
      }

      const advDetails = document.createElement('details');
      advDetails.className = 'adv-details';
      advDetails.open = Boolean(state.advSettingsOpen);
      advDetails.addEventListener('toggle', () => { state.advSettingsOpen = advDetails.open; });
      const advSum = document.createElement('summary');
      advSum.textContent = 'More settings';
      const advBody = document.createElement('div');
      advBody.className = 'adv-body';

      const gtLine = document.createElement('div');
      gtLine.className = 'muted';
      const gt = state.groundTruth;
      if (gt && Number(gt.connectedServers || 0) > 0) {
        const projLabel = gt.matchedProject
          ? `${gt.matchedProject}${gt.matchedSessionTitle ? ` · ${gt.matchedSessionTitle}` : ''}${gt.scopeMode === 'manual' ? ' (pinned)' : ''}`
          : `${Number(gt.connectedServers)} server${Number(gt.connectedServers) > 1 ? 's' : ''}`;
        const curChatTitle = typeof adapter.detectConversationTitle === 'function' ? adapter.detectConversationTitle(document) : '';
        const planIsActive = gt.hasPlan && isPlanRelevantToSession(gt, {
          sessionActivitySinceMs: state.sessionActivitySinceMs,
          chatTitle: curChatTitle,
        });
        const planTxt = gt.hasPlan
          ? (planIsActive
            ? `Plan ${gt.doneSteps || 0}/${gt.totalSteps || 0} done${gt.nextStepTitle ? ` (next: ${gt.nextStepTitle})` : ''}`
            : `Other/stale plan ${gt.doneSteps || 0}/${gt.totalSteps || 0} (ignored)`)
          : 'No active plan';
        gtLine.textContent = `MCP ground truth (${projLabel}): ${planTxt}`;
      } else if (gt && gt.scopeMode === 'none') {
        gtLine.textContent = 'MCP ground truth: DOM only (tab unbound)';
      } else if (gt && Number(gt.availableServers || 0) > 0) {
        const av = Number(gt.availableServers);
        gtLine.textContent = `MCP ground truth: ${av} server${av > 1 ? 's' : ''} active, none matched to this chat (DOM mode)`;
      } else if (typeof window.__reboundCdpSend === 'function') {
        gtLine.textContent = 'MCP ground truth: CDP bridge ready (no running MCP server)';
      } else if (hasBridgeTransport()) {
        gtLine.textContent = 'MCP ground truth: extension bridge ready (no running MCP server)';
      } else {
        gtLine.textContent = 'DOM tags: [REBOUND_DONE] / [REBOUND_ASK]';
      }
      advBody.append(gtLine);

      if (allowProjectSelector && !adapter.supportsToolBridge && activeProjs.length) {
        const strip = document.createElement('div');
        strip.className = 'proj-strip';
        const makeScopeBtn = (label, scopeKey, title, active, iconUrl, isCustom) => {
          const chip = document.createElement('button');
          chip.type = 'button';
          chip.className = `proj-chip${active ? ' active' : ''}`;
          chip.title = title;
          if (iconUrl) {
            const img = makeIconImg(iconUrl, isCustom ? 'proj-chip-ico custom' : 'proj-chip-ico', isCustom ? 18 : 14, label);
            if (img) chip.append(img);
          }
          const nm = document.createElement('span');
          nm.className = 'proj-chip-name';
          nm.textContent = label;
          chip.append(nm);
          chip.addEventListener('click', () => setProjectScope(scopeKey));
          return chip;
        };
        strip.append(
          makeScopeBtn('Auto', 'auto', 'Auto-match this chat to its MCP project (DOM-only if unrelated)', state.projectScope === 'auto', '', false),
          makeScopeBtn('DOM only', 'none', 'Ignore MCP plans/jobs on this tab (pure DOM + protocol tags)', state.projectScope === 'none', '', false)
        );
        for (const p of activeProjs) {
          const key = p.port ? String(p.port) : String(p.folder || p.name || '');
          const isSelected = state.projectScope === key || (state.projectScope === 'auto' && gt && gt.scopeMatched && gt.matchedProject === p.name);
          strip.append(makeScopeBtn(p.name, key, `Pin this tab to ${p.folder || p.name}`, Boolean(isSelected), p.iconDataUrl || getDefaultIconSrc(), isCustomIconProj(p)));
        }
        (adapter.supportsToolBridge ? advBody : ctrl).append(strip);
      }

      if (adapter.supportsToolBridge) {
        advBody.append(attachRow, autoDraftRow);
        const tipLine = document.createElement('div');
        tipLine.className = 'muted';
        tipLine.textContent = 'Composer: @file · /plan /diff /git /handoff /tools';
        advBody.append(tipLine);
      }

      if (adapter.supportsQuotaMonitor !== false) {
      // Live Usage / Quota Monitor card (explicitly lists supported platforms: Gemini Web + Claude.ai)
      const usageBox = document.createElement('div');
      usageBox.className = 'card';
      usageBox.setAttribute('data-rebound-usage-box', '1');
      usageBox.style.padding = '8px 10px';
      usageBox.style.gap = '4px';
      const usageHead = document.createElement('div');
      usageHead.className = 'row';
      const usageTitle = document.createElement('strong');
      usageTitle.style.fontSize = '11.5px';
      usageTitle.textContent = adapter.id === 'claude' ? 'Claude.ai Quota' : 'Gemini Quota';
      const usageScopeBadge = document.createElement('span');
      usageScopeBadge.className = 'muted';
      usageScopeBadge.setAttribute('data-rebound-quota-platforms', '1');
      usageScopeBadge.textContent = 'Supported: Gemini Web · Claude.ai';
      usageHead.append(usageTitle, usageScopeBadge);
      usageBox.append(usageHead);

      if (adapter.id === 'gemini') {
        const g = state.geminiUsage || {};
        const uLine = document.createElement('div');
        uLine.className = 'muted';
        if (g.pct5h != null || g.pct7d != null) {
          const r5 = g.resetTime5h ? ` (resets ${formatUsageResetCountdown(g.resetTime5h)})` : '';
          const r7 = g.resetTime7d ? ` (resets ${formatUsageResetCountdown(g.resetTime7d)})` : '';
          uLine.textContent = `5h: ${g.pct5h != null ? g.pct5h + '%' : '--'}${r5} · 7d: ${g.pct7d != null ? g.pct7d + '%' : '--'}${r7}`;
          if (g.pct5h != null && Number(g.pct5h) >= (state.autoWrapUpPct || 90)) {
            uLine.style.color = '#f59e0b';
            uLine.style.fontWeight = '600';
          }
        } else if (g.status === 'error') {
          uLine.textContent = 'Waiting for Gemini session token (jSf9Qc retry)...';
        } else {
          uLine.textContent = '5h / 7d live quota: connecting...';
        }
        usageBox.append(uLine);
      } else if (adapter.id === 'claude') {
        const cw = state.claudeUsageWarning;
        const uLine = document.createElement('div');
        uLine.className = 'muted';
        if (cw && cw.matched) {
          uLine.textContent = `Alert (${cw.pct}%): ${cw.rawText}`;
          uLine.style.color = '#f59e0b';
          uLine.style.fontWeight = '600';
        } else {
          uLine.textContent = 'Watching Claude.ai DOM for 90% warning & rate limits.';
        }
        usageBox.append(uLine);
      }
      ctrl.append(usageBox);
      }

      const turnsBox = document.createElement('div');
      turnsBox.className = 'turns-box';
      const turnsTop = document.createElement('div');
      turnsTop.className = 'turns-top';
      const maxLbl = document.createElement('span');
      maxLbl.className = 'muted';
      maxLbl.textContent = 'Max consecutive turns';
      const curCap = normalizeTurnCap(state.maxConsecutive, DEFAULT_CONFIG.maxConsecutive);
      const maxInp = document.createElement('input');
      maxInp.type = 'text';
      maxInp.inputMode = 'numeric';
      maxInp.className = 'turns-input';
      maxInp.dataset.role = 'max-turns-input';
      maxInp.value = curCap === 0 ? '∞' : String(curCap);
      maxInp.title = 'Click to type a number (0 = ∞, max 5000) and press Enter';
      maxInp.setAttribute('aria-label', 'Max consecutive turns (0 = unlimited, 1 to 5000)');

      const parseTurnInput = (raw) => {
        const s = String(raw == null ? '' : raw).trim().toLowerCase();
        if (!s) return null;
        if (s === '∞' || s === 'inf' || s === 'infinity' || s === 'unlimited' || s === 'illimite' || s === 'illimit\\u00e9') return 0;
        if (!/^\d+$/.test(s)) return null;
        const n = Number(s);
        return Number.isFinite(n) ? Math.max(0, Math.min(5000, Math.round(n))) : null;
      };
      const commitMaxInput = () => {
        const parsed = parseTurnInput(maxInp.value);
        if (parsed === null) {
          maxInp.value = curCap === 0 ? '∞' : String(curCap);
          return;
        }
        state.maxConsecutive = parsed;
        try { localStorage.setItem(`rebound_ac_max_turns_v1:${adapter.id}`, String(parsed)); } catch { /* ignore */ }
        render();
      };
      maxInp.addEventListener('focus', () => {
        if (maxInp.value === '∞') maxInp.value = '0';
        maxInp.select();
      });
      maxInp.addEventListener('keydown', (ev) => {
        if (ev.key === 'Enter') {
          ev.preventDefault();
          commitMaxInput();
          maxInp.blur();
        } else if (ev.key === 'Escape') {
          ev.preventDefault();
          maxInp.value = curCap === 0 ? '∞' : String(curCap);
          maxInp.blur();
        }
      });
      maxInp.addEventListener('blur', () => {
        commitMaxInput();
      });
      turnsTop.append(maxLbl, maxInp);

      const presetsRow = document.createElement('div');
      presetsRow.className = 'turns-presets';
      const quickPresets = [
        { value: 8, label: '8' },
        { value: 15, label: '15' },
        { value: 25, label: '25' },
        { value: 50, label: '50' },
        { value: 100, label: '100' },
        { value: 0, label: '∞' },
      ];
      for (const pr of quickPresets) {
        const pb = document.createElement('button');
        pb.type = 'button';
        pb.className = 'turns-preset-btn' + (pr.value === curCap ? ' active' : '');
        pb.dataset.turnsPreset = String(pr.value);
        pb.textContent = pr.label;
        pb.title = pr.value === 0 ? 'Unlimited (∞)' : `Set max turns to ${pr.value}`;
        pb.addEventListener('click', () => {
          state.maxConsecutive = pr.value;
          try { localStorage.setItem(`rebound_ac_max_turns_v1:${adapter.id}`, String(pr.value)); } catch { /* ignore */ }
          render();
        });
        presetsRow.append(pb);
      }
      turnsBox.append(turnsTop, presetsRow);
      ctrl.append(turnsBox);

      const retryRow = document.createElement('div');
      retryRow.className = 'row';
      const retryLbl = document.createElement('span');
      retryLbl.className = 'muted';
      retryLbl.textContent = 'Auto-retry errors (max)';
      const retryInp = Object.assign(document.createElement('input'), {
        type: 'number',
        min: '0',
        max: '10',
        value: String(state.maxRetries != null ? state.maxRetries : DEFAULT_CONFIG.maxRetries),
        title: 'Automatic retries on transient server-busy / network errors (0 = disable)',
      });
      retryInp.setAttribute('data-rebound-max-retries', '1');
      retryInp.addEventListener('change', () => {
        const v = Math.max(0, Math.min(10, parseInt(retryInp.value, 10) || 0));
        state.maxRetries = v;
        retryInp.value = String(v);
        try { localStorage.setItem(`rebound_ac_max_retries_v1:${adapter.id}`, String(v)); } catch { /* ignore */ }
        render();
      });
      retryRow.append(retryLbl, retryInp);
      advBody.append(retryRow);

      const delayRow = document.createElement('div');
      delayRow.className = 'row';
      const delayLbl = document.createElement('span');
      delayLbl.className = 'muted';
      delayLbl.textContent = 'Delay before continue (s)';
      const delayInp = Object.assign(document.createElement('input'), {
        type: 'number',
        min: '0',
        max: '300',
        value: String(state.minDelaySec || 0),
        title: 'Minimum wait in seconds before each auto-continue (0 = instant unless async process detected)',
      });
      delayInp.addEventListener('change', () => {
        const v = Math.max(0, Math.min(300, parseInt(delayInp.value, 10) || 0));
        state.minDelaySec = v;
        delayInp.value = String(v);
        try { localStorage.setItem(`rebound_ac_min_delay_v1:${adapter.id}`, String(v)); } catch { /* ignore */ }
        render();
      });
      delayRow.append(delayLbl, delayInp);
      advBody.append(delayRow);

      const jitterRow = document.createElement('div');
      jitterRow.className = 'row';
      const jitterLbl = document.createElement('span');
      jitterLbl.className = 'muted';
      jitterLbl.textContent = 'Random jitter max (s)';
      const jitterInp = Object.assign(document.createElement('input'), {
        type: 'number',
        min: '0',
        max: '60',
        value: String(state.jitterMaxSec || 0),
        title: 'Optional random extra delay (0..60s) added before actions for more natural pacing',
      });
      jitterInp.setAttribute('data-rebound-jitter-max', '1');
      jitterInp.addEventListener('change', () => {
        const v = Math.max(0, Math.min(60, parseInt(jitterInp.value, 10) || 0));
        state.jitterMaxSec = v;
        jitterInp.value = String(v);
        try { localStorage.setItem(`rebound_ac_jitter_max_v1:${adapter.id}`, String(v)); } catch { /* ignore */ }
        render();
      });
      jitterRow.append(jitterLbl, jitterInp);
      advBody.append(jitterRow);

      const hourlyRow = document.createElement('div');
      hourlyRow.className = 'row';
      const hourlyLbl = document.createElement('span');
      hourlyLbl.className = 'muted';
      hourlyLbl.textContent = `Hourly action cap (0=∞)`;
      const hourlyInp = Object.assign(document.createElement('input'), {
        type: 'number',
        min: '0',
        max: '500',
        value: String(state.hourlyCap || 0),
        title: 'Max actions per rolling 60-minute window (0 = unlimited)',
      });
      hourlyInp.setAttribute('data-rebound-hourly-cap', '1');
      hourlyInp.addEventListener('change', () => {
        const v = Math.max(0, Math.min(500, parseInt(hourlyInp.value, 10) || 0));
        state.hourlyCap = v;
        hourlyInp.value = String(v);
        try { localStorage.setItem(`rebound_ac_hourly_cap_v1:${adapter.id}`, String(v)); } catch { /* ignore */ }
        render();
      });
      hourlyRow.append(hourlyLbl, hourlyInp);
      advBody.append(hourlyRow);

      const asyncRow = document.createElement('div');
      asyncRow.className = 'row';
      const asyncLbl = document.createElement('span');
      asyncLbl.className = 'muted';
      asyncLbl.textContent = 'Async / check-later wait (s)';
      const asyncInp = Object.assign(document.createElement('input'), {
        type: 'number',
        min: '5',
        max: '300',
        value: String(state.asyncWaitDefaultSec || DEFAULT_CONFIG.asyncWaitDefaultSec),
        title: 'Default wait (with progressive backoff) when the model says a task is still running or to check later',
      });
      asyncInp.addEventListener('change', () => {
        const v = Math.max(5, Math.min(300, parseInt(asyncInp.value, 10) || DEFAULT_CONFIG.asyncWaitDefaultSec));
        state.asyncWaitDefaultSec = v;
        asyncInp.value = String(v);
        render();
      });
      asyncRow.append(asyncLbl, asyncInp);
      advBody.append(asyncRow);

      const backoffRow = document.createElement('div');
      backoffRow.className = 'row';
      const backoffLbl = document.createElement('label');
      backoffLbl.style.display = 'inline-flex';
      backoffLbl.style.alignItems = 'center';
      backoffLbl.style.gap = '7px';
      backoffLbl.style.cursor = 'pointer';
      const backoffCb = Object.assign(document.createElement('input'), { type: 'checkbox', checked: state.backoffEnabled !== false });
      backoffCb.addEventListener('change', () => {
        state.backoffEnabled = backoffCb.checked;
        render();
      });
      const backoffTxt = document.createElement('span');
      backoffTxt.className = 'muted';
      backoffTxt.textContent = 'Progressive backoff on pending tasks';
      backoffLbl.append(backoffCb, backoffTxt);
      backoffRow.append(backoffLbl);
      advBody.append(backoffRow);

      if (adapter.supportsQuotaMonitor !== false) {
      const wrapRow = document.createElement('div');
      wrapRow.className = 'row';
      const wrapLbl = document.createElement('label');
      wrapLbl.style.display = 'inline-flex';
      wrapLbl.style.alignItems = 'center';
      wrapLbl.style.gap = '7px';
      wrapLbl.style.cursor = 'pointer';
      const wrapCb = Object.assign(document.createElement('input'), { type: 'checkbox', checked: state.autoWrapUpEnabled !== false });
      wrapCb.addEventListener('change', () => {
        state.autoWrapUpEnabled = wrapCb.checked;
        render();
      });
      const wrapTxt = document.createElement('span');
      wrapTxt.className = 'muted';
      wrapTxt.textContent = `Auto wrap-up at ${state.autoWrapUpPct || 90}%+ quota (Gemini Web & Claude.ai)`;
      wrapLbl.append(wrapCb, wrapTxt);
      wrapRow.append(wrapLbl);
      advBody.append(wrapRow);
      }

      const confirmRow = document.createElement('div');
      confirmRow.className = 'row';
      const confirmLbl = document.createElement('label');
      confirmLbl.style.display = 'inline-flex';
      confirmLbl.style.alignItems = 'center';
      confirmLbl.style.gap = '7px';
      confirmLbl.style.cursor = 'pointer';
      confirmLbl.title = 'Ask confirmation before Reject, Reset counter, or Ignore & continue actions (STOP and draft pause stay instant)';
      const confirmCb = Object.assign(document.createElement('input'), {
        type: 'checkbox',
        checked: state.confirmDestructive !== false,
      });
      confirmCb.setAttribute('data-rebound-confirm-toggle', '1');
      confirmCb.addEventListener('change', () => {
        state.confirmDestructive = confirmCb.checked;
        if (!state.confirmDestructive) state.pendingUiConfirm = null;
        try { localStorage.setItem('rebound_ac_confirm_destructive_v1', state.confirmDestructive ? '1' : '0'); } catch { /* ignore */ }
        runChatDomEnhancement();
        render();
      });
      const confirmTxt = document.createElement('span');
      confirmTxt.className = 'muted';
      confirmTxt.textContent = 'Confirm reject / reset / ignore-draft';
      confirmLbl.append(confirmCb, confirmTxt);
      confirmRow.append(confirmLbl);
      advBody.append(confirmRow);

      const modeRow = document.createElement('div');
      modeRow.className = 'row';
      const modeLbl = document.createElement('span');
      modeLbl.className = 'muted';
      modeLbl.textContent = 'Continue mode';
      const modeSeg = document.createElement('div');
      modeSeg.className = 'seg-modes';
      modeSeg.setAttribute('role', 'radiogroup');
      const curContinueMode = state.continueMode || 'until_done';
      for (const [val, label, tip] of [
        ['until_done', 'Until done', 'Auto-continue until the assistant finishes or emits [REBOUND_DONE]'],
        ['cues_only', 'Cues only', 'Only auto-continue when an explicit continuation cue or cutoff is detected'],
      ]) {
        const mb = document.createElement('button');
        mb.type = 'button';
        mb.className = 'seg-mode-btn' + (curContinueMode === val ? ' active' : '');
        mb.textContent = label;
        mb.title = tip;
        mb.setAttribute('aria-pressed', String(curContinueMode === val));
        mb.addEventListener('click', ev => {
          ev.stopPropagation();
          state.continueMode = val === 'cues_only' ? 'cues_only' : 'until_done';
          try { localStorage.setItem(`rebound_ac_continue_mode_v1:${adapter.id}`, state.continueMode); } catch { /* ignore */ }
          if (state.enabled && state.continueMode === 'until_done') {
            lastProcessedEl = null;
            lastProcessedRaw = '';
            const turnsNow = adapter.findModelTurns(document);
            if (turnsNow.length) {
              const li = turnsNow.length - 1;
              const lt = adapter.extractTurnText(turnsNow[li]);
              if (lt) seenTurnKeys.delete(makeTurnKey(turnsNow[li], li, lt));
            }
            evaluatePage().catch(() => {});
          }
          render();
        });
        modeSeg.append(mb);
      }
      modeRow.append(modeLbl, modeSeg);
      advBody.append(modeRow);

      const presetRow = document.createElement('div');
      presetRow.className = 'row';
      const presetLbl = document.createElement('span');
      presetLbl.className = 'muted';
      presetLbl.textContent = 'Default prompt style';
      const presetSeg = document.createElement('div');
      presetSeg.className = 'seg-modes';
      presetSeg.setAttribute('role', 'radiogroup');
      const curPromptPreset = state.promptPreset || 'general';
      for (const [val, label] of [
        ['general', 'General'],
        ['dev', 'Dev / Code'],
      ]) {
        const pb = document.createElement('button');
        pb.type = 'button';
        pb.className = 'seg-mode-btn' + (curPromptPreset === val ? ' active' : '');
        pb.textContent = label;
        pb.setAttribute('aria-pressed', String(curPromptPreset === val));
        pb.addEventListener('click', ev => {
          ev.stopPropagation();
          state.promptPreset = val === 'dev' ? 'dev' : 'general';
          savePromptPresetForProfile(state.promptPreset, {
            hostname: typeof location !== 'undefined' ? location.hostname : '',
            accountId: adapter && adapter.id === 'gemini' ? getGeminiAccountContext(typeof location !== 'undefined' ? location.pathname : '/').accountId : '',
          }).catch(() => {});
          render();
        });
        presetSeg.append(pb);
      }
      presetRow.append(presetLbl, presetSeg);
      advBody.append(presetRow);

      const prLbl = document.createElement('span');
      prLbl.className = 'muted';
      prLbl.textContent = 'Custom continuation prompt (leave blank for smart contextual prompt)';
      const prTa = Object.assign(document.createElement('textarea'), {
        placeholder: 'Optional override prompt...',
        value: state.customPrompt,
      });
      prTa.addEventListener('input', () => { state.customPrompt = prTa.value; });
      advBody.append(prLbl, prTa);
      advDetails.append(advSum, advBody);

      const btnRow = document.createElement('div');
      btnRow.className = 'act-grid-sm';
      const bManual = Object.assign(document.createElement('button'), { type: 'button', className: 'btn primary sm', textContent: 'Continue once now' });
      bManual.addEventListener('click', async () => {
        const turns = adapter.findModelTurns(document);
        const lastTurn = turns[turns.length - 1];
        const lastTxt = lastTurn ? adapter.extractTurnText(lastTurn) : '';
        const gtNow = await fetchGroundTruth(lastTxt);
        const usageNow = getLiveUsageQuotaSnapshot(document);
        const snap = { lastTurnText: lastTxt, groundTruth: gtNow, usageQuota: usageNow, contextPct: usageNow ? usageNow.pct : 0 };
        const comp = adapter.findComposer(document);
        const draft = comp ? getEditableText(comp) : '';
        const basePrompt = buildContinuationPrompt(snap, state, state.consecutiveCount + 1);
        const merged = mergePromptWithComposerDraft(basePrompt, draft, state.lastSubmittedPrompt, state.autoInjectedPrompts);
        recordAutoInjectedPrompt(merged.text);
        const sendRes = await adapter.submitPrompt(document, merged.text, { allowNonEmpty: true, autoInjectedPrompts: state.autoInjectedPrompts });
        const sentOk = Boolean(sendRes && (sendRes === true || sendRes.ok));
        if (sentOk) {
          state.lastSubmittedPrompt = merged.text;
          state.composerDraftArmed = false;
        }
        addLog(
          'manual',
          sentOk
            ? (merged.mergedDraft ? 'Sent continuation + composer text' : 'Sent continuation prompt')
            : ((sendRes && sendRes.reason) || 'Composer not found'),
          sentOk
        );
      });
      const bReset = Object.assign(document.createElement('button'), { type: 'button', className: 'btn sm', textContent: 'Reset counter' });
      bReset.addEventListener('click', () => {
        requestUiConfirm({
          title: 'Reset all counters?',
          note: 'Clears consecutive turn count, retry count, auto-allow count, wrap-up lock, and stagnation history.',
          confirmLabel: 'Reset counter',
          danger: true,
          onConfirm: () => {
            state.consecutiveCount = 0;
            state.consecutiveRetries = 0;
            state.consecutiveSubmitFails = 0;
            state.allowCount = 0;
            state.asyncWaitStreak = 0;
            state.sessionWrapUpSent = false;
            state.sessionActivitySinceMs = Date.now();
            waitedTurnKey = '';
            clearDelayState();
            clearActedTurn();
            state.previousTexts = [];
            render();
          },
        });
      });
      // This tab, seen and used in the Browser tab of rebound-mcp once switched on here.
      const bShow = Object.assign(document.createElement('button'), { type: 'button', className: 'btn sm', title: 'See and use this tab in the Browser tab of rebound-mcp' });
      const askShow = async on => {
        const r = await sendToolBridgeMsg({ type: 'SHOW_IN_REBOUND', on }).catch(err => ({ ok: false, error: String(err) }));
        if (r && r.ok) state.shownInRebound = Boolean(r.shown);
        else if (on !== undefined) addLog('browser', (r && r.error) || 'rebound-mcp is not running.', false);
        paintShow();
      };
      const paintShow = () => {
        bShow.textContent = state.shownInRebound ? 'Shown in Rebound ✓' : 'Show in Rebound';
        bShow.setAttribute('aria-pressed', String(Boolean(state.shownInRebound)));
      };
      bShow.addEventListener('click', () => askShow(!state.shownInRebound));
      paintShow();
      // It can also be stopped from rebound-mcp: asked again while the panel is open.
      if (Date.now() - (state.shownAskedAt || 0) > 3000) { state.shownAskedAt = Date.now(); askShow(); }
      const bHarness = Object.assign(document.createElement('button'), {
        type: 'button',
        className: 'btn sm',
        textContent: 'Setup Harness',
        title: 'Run built-in /rebound-harness skill to audit or configure hooks, AGENTS.md & skills (asks confirmation before sending)',
      });
      bHarness.addEventListener('click', () => {
        const matchedName = (state.groundTruth && state.groundTruth.matchedProject)
          || (activeProjs.length === 1 ? activeProjs[0].name : '');
        state.harnessDraft = buildHarnessCommandPrompt(matchedName);
        state.harnessConfirmOpen = !state.harnessConfirmOpen;
        render();
      });
      const bExtract = Object.assign(document.createElement('button'), {
        type: 'button',
        className: 'btn sm',
        textContent: 'Extract media',
        title: 'Save generated images, SVGs, audio, or video from the latest response into your connected project folder',
      });
      bExtract.addEventListener('click', async () => {
        bExtract.disabled = true;
        try {
          const exRes = await extractLatestTurnMedia({ outputDir: 'gemini-media', filenamePrefix: 'gemini-asset' });
          if (exRes && exRes.ok) {
            addLog('extract', `Saved ${exRes.count} media -> ${exRes.project}/${exRes.outputDir}`, true);
          } else {
            addLog('extract', (exRes && exRes.error) || 'No generated media found', false);
          }
        } finally {
          bExtract.disabled = false;
        }
      });
      if (adapter.supportsToolBridge) {
        btnRow.append(bManual, bShow, bReset);
        const advToolRow = document.createElement('div');
        advToolRow.className = 'act-grid-sm';
        advToolRow.append(bExtract, bHarness);
        advBody.append(advToolRow);
      } else {
        btnRow.append(bManual, bShow, bExtract, bHarness, bReset);
      }
      ctrl.append(btnRow, advDetails);

      if (state.harnessConfirmOpen) {
        const cBox = document.createElement('div');
        cBox.className = 'confirm-box';
        const cTitle = document.createElement('div');
        cTitle.className = 'confirm-title';
        cTitle.textContent = `Confirm sending ${HARNESS_COMMAND} prompt?`;
        const cNote = document.createElement('div');
        cNote.className = 'muted';
        cNote.textContent = 'This will inject and submit the built-in Rebound Harness command into the chat composer.';
        const cTa = Object.assign(document.createElement('textarea'), {
          value: state.harnessDraft || buildHarnessCommandPrompt(''),
        });
        cTa.addEventListener('input', () => { state.harnessDraft = cTa.value; });
        const cRow = document.createElement('div');
        cRow.className = 'row';
        const bSendHarness = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'btn primary sm',
          textContent: `Send ${HARNESS_COMMAND}`,
        });
        bSendHarness.addEventListener('click', async () => {
          const promptText = String(state.harnessDraft || buildHarnessCommandPrompt('')).trim();
          if (!promptText) return;
          state.harnessConfirmOpen = false;
          render();
          recordAutoInjectedPrompt(promptText);
          const sendRes = await adapter.submitPrompt(document, promptText, { allowNonEmpty: true, autoInjectedPrompts: state.autoInjectedPrompts });
          const sentOk = Boolean(sendRes && (sendRes === true || sendRes.ok));
          if (sentOk) {
            state.lastSubmittedPrompt = promptText;
            state.composerDraftArmed = false;
          }
          addLog(
            'harness',
            sentOk
              ? `Sent ${HARNESS_COMMAND} prompt`
              : ((sendRes && sendRes.reason) || 'Composer not found'),
            sentOk
          );
        });
        const bCancelHarness = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'btn sm',
          textContent: 'Cancel',
        });
        bCancelHarness.addEventListener('click', () => {
          state.harnessConfirmOpen = false;
          render();
        });
        cRow.append(bSendHarness, bCancelHarness);
        cBox.append(cTitle, cNote, cTa, cRow);
        ctrl.append(cBox);
      }
      drawer.append(ctrl);

      if (state.log.length) {
        const logCard = document.createElement('div');
        logCard.className = 'card';
        const lh = document.createElement('strong');
        lh.textContent = 'Auto-continue log';
        const list = document.createElement('div');
        list.className = 'log';
        for (const entry of state.log) {
          const item = document.createElement('div');
          item.className = 'log-item' + (entry.ok ? '' : ' err');
          const l = document.createElement('span');
          l.textContent = (entry.ok ? '✓ ' : '✕ ') + entry.label;
          const r = document.createElement('span');
          r.className = 'muted';
          r.textContent = entry.ts;
          item.append(l, r);
          list.append(item);
        }
        logCard.append(lh, list);
        drawer.append(logCard);
      }
    }

    pill.addEventListener('click', () => {
      if (pillDragMoved) {
        pillDragMoved = false;
        return;
      }
      if (state.pillCollapsed) {
        state.pillCollapsed = false;
        try { localStorage.setItem('rebound_ac_pill_collapsed_v1', '0'); } catch { /* ignore */ }
        render();
        return;
      }
      state.drawerOpen = !state.drawerOpen;
      render();
      if (state.drawerOpen) {
        fetchGroundTruth().then(gt => { if (gt) render(); });
        if (adapter.supportsToolBridge) {
          const isStale = !state.toolBridgeLastSyncAt || (Date.now() - state.toolBridgeLastSyncAt > 15000);
          if (isStale || state.toolBridgeExtInvalidated) {
            refreshToolBridgeState(false).catch(() => {});
          }
          runChatDomEnhancement();
        }
      }
    });

    snapshotCurrentTurns();
    if (carryover) {
      if (carryover.maxConsecutive !== undefined) state.maxConsecutive = carryover.maxConsecutive;
      if (carryover.autoAllow !== undefined) state.autoAllow = carryover.autoAllow;
      if (carryover.continueMode !== undefined) state.continueMode = carryover.continueMode;
      if (carryover.promptPreset !== undefined) {
        promptPresetExplicit = true;
        state.promptPreset = carryover.promptPreset;
      }
      if (carryover.minDelaySec !== undefined) state.minDelaySec = carryover.minDelaySec;
      if (carryover.safeMode !== undefined) state.safeMode = carryover.safeMode;
      if (carryover.shieldProfile !== undefined) state.shieldProfile = carryover.shieldProfile;
      if (carryover.jitterMaxSec !== undefined) state.jitterMaxSec = carryover.jitterMaxSec;
      if (carryover.hourlyCap !== undefined) state.hourlyCap = carryover.hourlyCap;
      if (carryover.enabled) {
        setEnabled(true);
        state.consecutiveCount = carryover.consecutiveCount || 0;
        state.sessionWrapUpSent = Boolean(carryover.sessionWrapUpSent);
        state.justEnabled = false;
        addLog('info', 'Preserved Auto-Continue ON across bridge reload/upgrade', true);
      }
    }
    consumePendingExternalConfig(null);
    render();
    syncAccountGuardFromBridge(true).then(() => render()).catch(() => {});
    fetchGroundTruth().then(gt => { if (gt) render(); });
    if (adapter.supportsToolBridge) {
      refreshToolBridgeState().then(() => {
        runChatDomEnhancement();
        render();
        deliverStartPrompt().catch(() => {});
      }).catch(() => {});
    }
    const onExternalConfigure = ev => {
      if (docRoot && docRoot.dataset && docRoot.dataset.reboundAcOwner && docRoot.dataset.reboundAcOwner !== instanceId) {
        return;
      }
      consumePendingExternalConfig(ev && ev.detail);
    };
    document.addEventListener('rebound-autocontinue-configure', onExternalConfigure);
    window.__reboundAutoContinueControl = {
      configure: applyExternalConfig,
      getState: getAutoStateSnapshot,
    };
    const onTakeover = ev => {
      const otherId = (ev && ev.detail && ev.detail.instanceId)
        || (docRoot && docRoot.dataset ? docRoot.dataset.reboundAcOwner : '');
      if (otherId && otherId !== instanceId) {
        unmountSelf();
      }
    };
    document.addEventListener('rebound-autocontinue-takeover', onTakeover);

    // Host-driven unthrottled tick (CDP or real-time Extension SSE port): keeps background tabs
    // firing even when Chromium clamps page timers.
    const runHostTick = () => {
      if (docRoot && docRoot.dataset && docRoot.dataset.reboundAcOwner && docRoot.dataset.reboundAcOwner !== instanceId) {
        unmountSelf();
        return;
      }
      mountHost();
      if (geminiAcct && (Date.now() - Number(state.geminiUsage.updatedAtMs || 0) >= 20000)) {
        pollGeminiUsage(false).catch(() => {});
      }
      if (!state.enabled) {
        tryStandaloneAutoClickContinue();
        return;
      }
      if (state.inFlight) return;
      const now = Date.now();
      if (pendingAllowDueAt && now >= pendingAllowDueAt) {
        if (allowTimer) {
          clearTimeout(allowTimer);
          allowTimer = null;
        }
        pendingAllowDueAt = 0;
        clickAllowAfterSettle().catch(() => {});
        return;
      }
      if (pendingSettleDueAt && now >= pendingSettleDueAt) {
        if (settleTimer) {
          clearTimeout(settleTimer);
          settleTimer = null;
        }
        pendingSettleDueAt = 0;
        actAfterSettle().catch(() => {});
        return;
      }
      if (state.delayUntil > 0 && now >= state.delayUntil) {
        evaluatePage().catch(() => {});
        return;
      }
      evaluatePage().catch(() => {});
    };
    const unsubCdpTick = typeof window.__reboundOnCdpTick === 'function'
      ? window.__reboundOnCdpTick(runHostTick)
      : () => {};

    let extTickPort = null;
    let extTickReconnectTimer = null;
    let extTickStopped = false;
    function connectExtTickPort() {
      if (extTickStopped || typeof window.__reboundCdpSend === 'function') return;
      if (typeof chrome === 'undefined' || !chrome.runtime || typeof chrome.runtime.connect !== 'function') return;
      try {
        const port = chrome.runtime.connect({ name: 'rebound-tab-tick' });
        extTickPort = port;
        port.onMessage.addListener(msg => {
          if (msg && msg.type === 'REBOUND_EXT_TICK') runHostTick();
        });
        port.onDisconnect.addListener(() => {
          if (extTickPort === port) extTickPort = null;
          if (!extTickStopped && !extTickReconnectTimer) {
            extTickReconnectTimer = setTimeout(() => {
              extTickReconnectTimer = null;
              connectExtTickPort();
            }, 5000);
          }
        });
      } catch { /* ignore when extension context is invalidated */ }
    }
    connectExtTickPort();
    const unsubExtTick = () => {
      extTickStopped = true;
      if (extTickReconnectTimer) { clearTimeout(extTickReconnectTimer); extTickReconnectTimer = null; }
      if (extTickPort) {
        try { extTickPort.disconnect(); } catch { /* ignore */ }
        extTickPort = null;
      }
    };

    // Lightweight host re-mount guard & background folder-icon sync (zero DOM polling when disabled)
    let gtTickCount = 0;
    const hostGuardTimer = setInterval(() => {
      if (docRoot && docRoot.dataset && docRoot.dataset.reboundAcOwner && docRoot.dataset.reboundAcOwner !== instanceId) {
        unmountSelf();
        return;
      }
      mountHost();
      if (adapter.supportsToolBridge && CA) {
        scheduleChatDomEnhancement();
      }
      if (!state.enabled && state.autoClickContinue) {
        tryStandaloneAutoClickContinue();
      }
      gtTickCount++;
      if (gtTickCount % 5 === 0 && hasBridgeTransport()) {
        fetchGroundTruth().then(gt => {
          if (gt) {
            render();
            if (state.enabled && state.autoAttach && collectPendingAttachments(gt, consumedAttachmentIds).ids.length > 0) {
              evaluatePage().catch(() => {});
            }
          }
        });
      }
      if (state.enabled && location.href !== state.lastUrl) {
        evaluatePage().catch(() => {});
      }
    }, 3000);

    /**
     * Sends the text a new chat was opened for (/handoff, or the start instruction the host sets again at every page load):
     * only into a blank thread, and only once per tab. Nothing is used up while the page has no composer (sign-in page).
     */
    async function deliverStartPrompt() {
      if (!CA || typeof CA.consumePendingHandoff !== 'function') return;
      for (let attempt = 0; !adapter.findComposer(document); attempt++) {
        if (attempt >= 14) return;
        await bgSleep(400);
      }
      const hasTurns = adapter.findModelTurns(document).length || (typeof adapter.findUserTurns === 'function' && adapter.findUserTurns(document).length);
      if (!isBlankChatUrl(location.href) || hasTurns) return;
      const handoff = CA.consumePendingHandoff(location.origin);
      const pending = handoff || window.__reboundPendingSeedPayload;
      if (!pending || !pending.prompt) return;
      const deliveredKey = `rebound_seed_delivered_${fnv1aHex(pending.prompt)}`;
      try { if (sessionStorage.getItem(deliveredKey)) return; } catch { /* ignore */ }
      if (Array.isArray(pending.projectIds) && pending.projectIds.length) {
        state.toolBridgeSelectedIds = pending.projectIds;
        saveSelectedToolBridgeIds();
      }
      if (pending.toolBridgeMode) state.toolBridgeMode = pending.toolBridgeMode;
      if (!state.enabled) setEnabled(true);
      state.inFlight = true;
      try {
        const res = await adapter.submitPrompt(document, pending.prompt, { allowNonEmpty: false });
        if (res === true || (res && res.ok) || adapter.isGenerating(document)) {
          try { sessionStorage.setItem(deliveredKey, '1'); } catch { /* ignore */ }
          delete window.__reboundPendingSeedPayload;
          state.lastUserSubmitAt = Date.now();
          state.lastUserSubmittedText = pending.prompt;
          addLog('info', 'Auto-armed /handoff context in fresh chat', true);
          setTimeout(() => { runChatDomEnhancement(); render(); }, 700);
        } else {
          if (handoff) CA.savePendingHandoff(location.origin, handoff);
          addLog('stop', `Start message not sent: ${(res && res.reason) || 'composer busy'} (reload this page to try again)`, false);
        }
      } finally {
        state.inFlight = false;
        render();
      }
    }

    function unmountSelf() {
      actionEpoch += 1;
      state.enabled = false;
      clearSafePending();
      const safeSt = typeof document !== 'undefined' && typeof document.getElementById === 'function'
        ? document.getElementById('rebound-safe-highlight-style')
        : null;
      if (safeSt && typeof safeSt.remove === 'function') safeSt.remove();
      unsubCdpTick();
      unsubExtTick();
      clearTimers();
      disconnectObserver();
      clearInterval(hostGuardTimer);
      if (chatDomEnhanceTimer) {
        clearTimeout(chatDomEnhanceTimer);
        chatDomEnhanceTimer = null;
      }
      if (geminiUsagePollTimer) {
        clearInterval(geminiUsagePollTimer);
        geminiUsagePollTimer = null;
      }
      if (geminiAcct) {
        window.removeEventListener('message', onGeminiUsageMessage);
        window.removeEventListener('storage', onWindowStorage);
      }
      if (typeof chrome !== 'undefined' && chrome.storage && chrome.storage.onChanged && typeof chrome.storage.onChanged.removeListener === 'function') {
        chrome.storage.onChanged.removeListener(onChromeStorageChanged);
      }
      document.removeEventListener('pointerdown', onDocPointerDown, true);
      document.removeEventListener('input', onDocInput, true);
      document.removeEventListener('paste', onDocComposerPasteOrDrop, true);
      document.removeEventListener('drop', onDocComposerPasteOrDrop, true);
      document.removeEventListener('change', onDocFileChange, true);
      document.removeEventListener('keydown', onDocKeydown, true);
      document.removeEventListener('click', onDocClick, true);
      document.removeEventListener('rebound-autocontinue-takeover', onTakeover);
      document.removeEventListener('rebound-autocontinue-configure', onExternalConfigure);
      if (host.isConnected) host.remove();
      if (docRoot && docRoot.dataset && docRoot.dataset.reboundAcOwner === instanceId) {
        delete docRoot.dataset.reboundAcOwner;
        delete docRoot.dataset.reboundAcVersion;
        delete docRoot.dataset.reboundAcHasCdp;
        delete docRoot.dataset.reboundAcState;
      }
      window.__reboundAutoContinueMounted = false;
      delete window.__reboundAutoContinueControl;
    }

    window.__reboundAutoContinueUnmount = unmountSelf;
  }

  function autoBoot() {
    if (typeof location === 'undefined' || typeof document === 'undefined') return false;
    const adapter = getAdapterForHost(location.hostname);
    if (!adapter) return false;
    if (document.readyState === 'loading') {
      document.addEventListener('DOMContentLoaded', () => mountAutoContinueUI(adapter), { once: true });
    } else if (!document.body) {
      setTimeout(() => autoBoot(), 150);
    } else {
      mountAutoContinueUI(adapter);
    }
    return true;
  }

  return {
    AUTOCONTINUE_VERSION,
    DEFAULT_CONFIG,
    ADAPTERS,
    registerAdapter,
    getAdapterForHost,
    detectStagnation,
    hasUnclosedCodeFence,
    hasOpenChecklistItems,
    hasExplicitContinueCue,
    hasExplicitDoneTag,
    hasExplicitAskTag,
    hasExplicitCompletionCue,
    hasBlockingUserQuestion,
    resolveScopedGroundTruth,
    extractExplicitConnectorNames,
    isPlanRelevantToSession,
    titleMatchScore,
    parseWaitDirective,
    parseAttachDirectives,
    parseExtractDirectives,
    collectPendingAttachments,
    isPermanentMissingAttachmentError,
    buildAttachmentFollowUpPrompt,
    buildExtractionFollowUpPrompt,
    extractMediaFromTurnDom,
    detectAsyncProcessWaitCue,
    parseRateLimitBanner,
    parseFrequencyThrottle,
    parseAccountLockUntilMs,
    parseAccountRiskBanner,
    detectAccountRiskInDoc,
    ACCOUNT_SHIELD_PROFILES,
    normalizeShieldProfile,
    getAccountShieldPolicy,
    computeBellJitterSec,
    pruneWindowLog,
    evaluateAccountShieldBudget,
    computeToolBridgePacingSec,
    evaluateStuckLiveWatchdog,
    SUPPORTED_QUOTA_PLATFORMS,
    PROMPT_PRESET_STORAGE_KEY,
    normalizePromptPreset,
    resolveProfileStorageKey,
    loadPromptPresetForProfile,
    savePromptPresetForProfile,
    extractFirstJsonArray,
    parseGeminiUsageResponse,
    getGeminiAccountContext,
    formatUsageResetCountdown,
    parseClaudeUsageWarningBanner,
    parseModelDowngradeBanner,
    wrapDomCodeProtocolTags,
    resolveEffectiveUsageQuota,
    closingBeforeStop,
    formatCountdownCompact,
    isMcpConnectingText,
    isManualStopBannerText,
    isTransientErrorText,
    isRetryableErrorText,
    findErrorScopedRetryButton,
    getChatConversationKey,
    isNewChatUrlTransition,
    isSameConversationUrl,
    isNonGenerationStopLabel,
    createTurnKeyResolver,
    isConfirmButtonLabel,
    isAllowButtonLabel,
    isNonToolPermissionContext,
    isToolPermissionContextText,
    hasExplicitAskTag,
    extractAskSnippet,
    classifyTurnState,
    isContextAmnesiaReply,
    extractRemainingStepsSummary,
    buildContextRecoveryPrompt,
    HARNESS_COMMAND,
    buildHarnessCommandPrompt,
    buildContinuationPrompt,
    getEditableText,
    detectActiveVoiceDictation,
    detectDeepSeekWebSearchActive,
    detectQwenWebSearchActive,
    inspectComposerDraft,
    resolveQueuedDraftAction,
    isStaleAutoContinueText,
    mergePromptWithComposerDraft,
    mergeUserMessageWithContinuation,
    normalizeTurnCap,
    computeSafeJitterSec,
    pruneHourlyActionLog,
    checkHourlyCap,
    resolveSafeModeAction,
    insertDraftIntoComposer,
    normalizeExternalAutoConfig,
    compareSemver,
    shouldYieldAutoContinueMount,
    extractCarryoverAutoState,
    formatTurnCap,
    formatPillSummary,
    autoBoot,
  };
});
