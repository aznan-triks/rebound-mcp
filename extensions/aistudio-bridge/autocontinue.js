/* global document, window, location, MutationObserver, CSSStyleSheet, getComputedStyle */
(function (root, factory) {
  const api = factory();
  if (typeof module === 'object' && module.exports) {
    module.exports = api;
  }
  if (root) {
    root.ReboundAutoContinue = api;
    if (typeof window !== 'undefined' && typeof document !== 'undefined') {
      api.autoBoot();
    }
  }
})(typeof globalThis !== 'undefined' ? globalThis : this, function () {
  'use strict';

  const AUTOCONTINUE_VERSION = '3.24.0';

  const DEFAULT_CONFIG = {
    enabled: false, // Disabled by default per tab — explicit user opt-in
    autoAllow: true, // Auto-accept Allow / Autoriser tool permission prompts while enabled
    continueMode: 'until_done', // 'until_done' (default: continue until explicit done or user question) | 'cues_only'
    promptPreset: 'general', // 'general' (neutral default) | 'dev' (tests/verification/commit)
    maxConsecutive: 8,
    maxRetries: 2,
    maxAutoAllows: 40,
    settleMs: 900,
    allowSettleMs: 380,
    cooldownMs: 1600,
    allowCooldownMs: 1100,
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
      /\blimite d['’]appels d['’]outils\b/i,
      /\btool[\s-]*call limit\b/i,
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
      /\b(?:restant|reste)\s+a\s+(?:executer|faire|traiter|terminer|completer|lancer|uploader|verifier|corriger)\b/i,
      /\b(?:prochaine\s+(?:relance|passe|etape|reponse)|au\s+prochain\s+[\u00ab"'`]?(?:tour|continue|go|message|prompt|envoi)|prochain\s+[\u00ab"'`]?(?:tour|continue|go|message|prompt))\b/i,
      /\b(?:remaining|left)\s+to\s+(?:run|execute|do|complete|finish|upload|process|check)\b/i,
      /\bnext\s+[\u00ab"'`]?(?:continue|prompt|message|turn|pass|run)\b/i,
      /\b(?<!(?:aucun|aucune|pas de|sans|0)\s)(?:[1-9]\d*\s+(?:[\w-]+\s+){0,2}restant(?:e?s)?|(?:etapes?|taches?|fichiers?|actions?|clips?|tests?|elements?|points?|parties?|blocs?)\s+restant(?:e?s)?)\b/i,
      /\b(?<!(?:aucun|aucune|no|nothing|0)\s)(?:[1-9]\d*\s+(?:[\w-]+\s+){0,2}remaining|remaining\s+(?:steps?|tasks?|files?|items?|clips?|tests?|work))\b/i,
      /\bil\s+(?:nous\s+)?reste\s+(?!(?:rien|plus\s+rien|aucun|aucune|0)\b)\S/i,
      /\b(?:encore\s+a\s+(?:faire|executer|traiter|terminer|lancer|uploader|verifier|corriger|completer)|still\s+(?:left|remaining|need(?:s)?\s+to|to\s+(?:do|run|finish|complete|upload)))\b/i,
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
      /\[REBOUND_CONTINUE\]/i,
    ];
    return patterns.some(re => re.test(ascii));
  }

  function isNewChatUrlTransition(prevUrl, nextUrl) {
    try {
      const p1 = new URL(String(prevUrl || '')).pathname.replace(/\/+$/, '');
      const p2 = new URL(String(nextUrl || '')).pathname.replace(/\/+$/, '');
      const wasNew = /^\/(?:u\/\d+\/)?app$/i.test(p1);
      const isSaved = /^\/(?:u\/\d+\/)?app\/[^/]+$/i.test(p2);
      return wasNew && isSaved;
    } catch {
      return false;
    }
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
   * Returns a preference score (0 = not an allow button, 1..4 = higher preferred)
   * for tool / MCP permission buttons ("Allow", "Autoriser", "Allow once", etc.).
   */
  function isAllowButtonLabel(rawText, hasContextOrNegativeSibling) {
    const raw = String(rawText || '').replace(/\s+/g, ' ').trim();
    if (!raw || raw.length > 56) return 0;
    const ascii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
    // Explicitly reject negative / refusal labels
    if (/^(?:don['’]?t|do\s+not|never|ne\s+pas|ne\s+jamais|disallow|deny|decline|reject|cancel|refuser|rejeter|annuler|ignorer|bloquer)\b/i.test(ascii)) {
      return 0;
    }
    // Priority 4: chat/session-scoped allow (best UX without widening global perms)
    if (/^(?:allow|autoriser)\s+(?:for\s+this\s+(?:chat|conversation|session|thread)|in\s+this\s+(?:chat|conversation)|this\s+(?:chat|conversation|session)|pour\s+(?:cette\s+(?:discussion|conversation|session)|ce\s+chat)|cette\s+discussion)$/i.test(ascii)) {
      return 4;
    }
    // Priority 3: explicit single-use or bare permission verbs
    if (/^(?:allow|autoriser|approve|approuver|authorize|authorise|permit|grant(?:\s+access)?|accorder(?:\s+l['’]?acces)?)$/i.test(ascii)) {
      return 3;
    }
    if (/^(?:allow|autoriser|approve|approuver)\s+(?:once|this\s+time|for\s+now|une\s+fois|cette\s+fois(?:-ci)?|pour\s+l['’]instant)$/i.test(ascii)) {
      return 3;
    }
    // Priority 2: always allow (fallback when no once/chat-scoped button exists)
    if (/^(?:always\s+allow|allow\s+always|toujours\s+autoriser|autoriser\s+toujours|always\s+approve|toujours\s+approuver)$/i.test(ascii)) {
      return 2;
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
      /\b(delete\s+(?:this\s+|the\s+)?(?:chat|conversation|account|history|gem)|supprimer\s+(?:cette\s+|ce\s+|le\s+|la\s+)?(?:discussion|conversation|compte|historique)|sign\s+out|log\s+out|se\s+deconnecter|deconnexion|clear\s+(?:all\s+)?history|effacer\s+l['’]?historique|permanently\s+delete|supprimer\s+definitivement)\b/i.test(ascii)
    );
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
      .replace(/[\u00ab"']\s*\[REBOUND_(?:DONE|ASK|CONTINUE)\]\s*[\u00bb"']/gi, ' ');
  }

  function hasExplicitCompletionCue(text) {
    const raw = String(text || '');
    if (!raw.trim()) return false;
    const unquotedTail = stripQuotedProtocolTags(raw).slice(-900);
    if (/\[REBOUND_DONE\]/i.test(unquotedTail)) return true;
    const tail = raw.slice(-900);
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
    return patterns.some(re => re.test(ascii));
  }

  function hasBlockingUserQuestion(text) {
    const raw = String(text || '');
    if (!raw.trim()) return false;
    const unquotedTail = stripQuotedProtocolTags(raw).slice(-900);
    if (/\[REBOUND_ASK\]/i.test(unquotedTail)) return true;
    if (hasExplicitContinueCue(raw)) return false;
    const tail = raw.slice(-900);
    const ascii = tail.normalize ? tail.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : tail;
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
    // Owner-only / credentials / explicit confirmation before risky action
    const ownerPatterns = [
      /\b(?:action\s+proprietaire|owner-only|mot\s+de\s+passe|cle\s+api|api\s+key|identifiants?\s+requis|connecte-toi|autorise\s+oauth|authorize\s+oauth|please\s+(?:provide|share|enter|sign\s+in|log\s+in)|peux-tu\s+(?:me\s+)?(?:donner|fournir|partager|confirmer)|merci\s+de\s+(?:fournir|confirmer|te\s+connecter))\b/i,
    ];
    return ownerPatterns.some(re => re.test(ascii));
  }

  function isTransientErrorText(text) {
    const raw = String(text || '').trim();
    if (!raw) return false;
    const ascii = raw.normalize ? raw.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : raw;
    return /(something went wrong|une erreur s'est produite|network error|erreur reseau|try again|reessayer|temporarily unavailable|rate limit|too many requests|connection lost|connexion perdue|failed to generate)/i.test(ascii);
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
    const maxConsecutive = Number(hist.maxConsecutive || DEFAULT_CONFIG.maxConsecutive);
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

    // Server ground truth (live MCP jobs, active tool calls, pending access approvals, plan_manage state)
    const gt = snap.groundTruth && Number(snap.groundTruth.connectedServers || 0) > 0 ? snap.groundTruth : null;
    if (gt) {
      const runningJobs = Number(gt.runningJobs || 0);
      const activeCalls = Number(gt.activeCalls || 0);
      if (runningJobs > 0 || activeCalls > 0) {
        return {
          state: 'mcp_busy',
          action: 'wait',
          reason: runningJobs > 0 ? `mcp_jobs_running (${runningJobs})` : `mcp_calls_active (${activeCalls})`,
        };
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
    if (snap.hasRetryButton || isTransientErrorText(errText)) {
      if (retries >= maxRetries) {
        return { state: 'error_limit', action: 'stop', reason: `max_retries_reached (${maxRetries})` };
      }
      return {
        state: 'transient_error',
        action: snap.hasRetryButton ? 'click_retry' : 'send_retry',
        reason: errText ? errText.slice(0, 80) : 'transient_error',
      };
    }

    if (count >= maxConsecutive) {
      return { state: 'limit_reached', action: 'stop', reason: `max_consecutive_reached (${maxConsecutive})` };
    }

    const hasRemainingPlan = Boolean(gt && gt.hasPlan && Number(gt.remainingSteps || 0) > Number(gt.blockedSteps || 0));
    const text = String(snap.lastTurnText || '').trim();
    if (!text && !snap.hasContinueButton && !hasRemainingPlan) {
      return { state: 'idle', action: 'wait', reason: 'no_turn_text' };
    }

    const stag = detectStagnation(text, hist.previousTexts);
    if (stag.stagnated) {
      return { state: 'stagnated', action: 'stop', reason: stag.reason };
    }

    if (snap.hasContinueButton) {
      return { state: 'needs_continue_button', action: 'click_continue', reason: 'continue_button_visible' };
    }

    const explicitContinue = hasExplicitContinueCue(text);
    const unclosedFence = hasUnclosedCodeFence(text);
    const openChecklist = hasOpenChecklistItems(text);
    const explicitDone = hasExplicitCompletionCue(text);
    const continueMode = String(hist.continueMode || DEFAULT_CONFIG.continueMode).toLowerCase();

    if (explicitDone && !explicitContinue && !unclosedFence && !openChecklist) {
      return { state: 'done', action: 'stop', reason: 'explicit_completion' };
    }

    if (snap.hasConfirmButton) {
      return { state: 'needs_confirm_button', action: 'click_confirm', reason: 'confirm_button_visible' };
    }

    if (unclosedFence) {
      return { state: 'needs_continue_prompt', action: 'send_prompt', reason: 'unclosed_code_fence' };
    }
    if (explicitContinue) {
      return { state: 'needs_continue_prompt', action: 'send_prompt', reason: 'explicit_continue_cue' };
    }
    if (openChecklist) {
      return { state: 'needs_continue_prompt', action: 'send_prompt', reason: 'open_checklist_items' };
    }

    if (hasBlockingUserQuestion(text)) {
      return { state: 'done', action: 'stop', reason: 'needs_user_input' };
    }

    if (gt && gt.hasPlan) {
      const totalSteps = Number(gt.totalSteps || 0);
      const remainingSteps = Number(gt.remainingSteps || 0);
      const blockedSteps = Number(gt.blockedSteps || 0);
      if (remainingSteps > 0) {
        if (blockedSteps > 0 && remainingSteps === blockedSteps) {
          return { state: 'done', action: 'stop', reason: 'mcp_plan_blocked' };
        }
        return {
          state: 'needs_continue_prompt',
          action: 'send_prompt',
          reason: 'mcp_plan_remaining',
          nextStepTitle: String(gt.nextStepTitle || ''),
        };
      }
      if (totalSteps > 0 && remainingSteps === 0) {
        return { state: 'done', action: 'stop', reason: 'mcp_plan_complete' };
      }
    }

    if (continueMode !== 'cues_only') {
      return { state: 'needs_continue_prompt', action: 'send_prompt', reason: 'until_done_active' };
    }

    return { state: 'done', action: 'stop', reason: 'completed_turn' };
  }

  function buildContinuationPrompt(snapshot, config, nextIndex) {
    const custom = String((config && config.customPrompt) || '').trim();
    if (custom) return custom;

    const preset = String((config && config.promptPreset) || DEFAULT_CONFIG.promptPreset).toLowerCase();
    const text = String((snapshot && snapshot.lastTurnText) || '');
    const gt = snapshot && snapshot.groundTruth ? snapshot.groundTruth : null;
    const nextStep = gt && gt.nextStepTitle ? String(gt.nextStepTitle).trim() : '';
    const isFrench = /\b(etape|suite|termine|verification|fichier|continuer|reprendre|envoie|prochaine|reponse|section|partie|tableau|resume)\b/i.test(
      text.normalize ? text.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : text
    );

    if (hasUnclosedCodeFence(text)) {
      return isFrench
        ? 'Continue exactement l\u00e0 o\u00f9 tu t\u2019es arr\u00eat\u00e9 pour terminer le bloc et poursuivre les \u00e9tapes restantes. D\u00e8s que tout est fini, termine par [REBOUND_DONE] (ou [REBOUND_ASK] si tu attends un choix humain).'
        : 'Continue right where you left off to finish the truncated block and complete the remaining steps. Once everything is finished, end with [REBOUND_DONE] (or [REBOUND_ASK] if waiting for human input).';
    }

    const stepNum = Number(nextIndex || 1);
    const stepHintFr = nextStep ? ` Prochaine \u00e9tape du plan : \u00ab ${nextStep} \u00bb.` : '';
    const stepHintEn = nextStep ? ` Next plan step: "${nextStep}".` : '';
    if (preset === 'dev') {
      return isFrench
        ? `Continue (relance auto #${stepNum}) : termine les \u00e9tapes restantes en cours (tests, v\u00e9rification, commit/livraison si pr\u00e9vu) sans r\u00e9p\u00e9ter ce qui est d\u00e9j\u00e0 fait.${stepHintFr} D\u00e8s que la t\u00e2che est compl\u00e8tement termin\u00e9e, termine par [REBOUND_DONE] (ou [REBOUND_ASK] si tu attends un choix humain).`
        : `Continue (auto-continue #${stepNum}): complete the remaining steps in progress (tests, verification, commit/release if applicable) without repeating completed work.${stepHintEn} Once the task is fully finished, end with [REBOUND_DONE] (or [REBOUND_ASK] if waiting for human input).`;
    }
    return isFrench
      ? `Continue (relance auto #${stepNum}) : poursuis exactement o\u00f9 tu t\u2019es arr\u00eat\u00e9 et termine les \u00e9tapes restantes sans r\u00e9p\u00e9ter ce qui est d\u00e9j\u00e0 fait.${stepHintFr} D\u00e8s que tout est termin\u00e9, termine par [REBOUND_DONE] (ou [REBOUND_ASK] si tu attends un choix humain).`
      : `Continue (auto-continue #${stepNum}): pick up right where you left off and complete the remaining steps without repeating completed work.${stepHintEn} Once everything is finished, end with [REBOUND_DONE] (or [REBOUND_ASK] if waiting for human input).`;
  }

  function isStaleAutoContinueText(draftText, basePrompt, lastSubmittedPrompt) {
    const draft = String(draftText || '').trim();
    if (!draft) return true;
    const normDraft = normalizeForCompare(draft);
    if (!normDraft) return true;
    if (basePrompt && normDraft === normalizeForCompare(basePrompt)) return true;
    if (lastSubmittedPrompt && normDraft === normalizeForCompare(lastSubmittedPrompt)) return true;
    if (/^continue\s*\((?:relance auto|auto-continue)\s*#\d+\)/i.test(draft)) return true;
    return false;
  }

  function mergePromptWithComposerDraft(basePrompt, draftText, lastSubmittedPrompt) {
    const base = String(basePrompt || '').trim();
    const draft = String(draftText || '').trim();
    if (!draft || isStaleAutoContinueText(draft, base, lastSubmittedPrompt)) {
      return { text: base, mergedDraft: false, draft: '' };
    }
    if (!base) {
      return { text: draft, mergedDraft: true, draft };
    }
    return { text: `${base}\n\n${draft}`, mergedDraft: true, draft };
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

  function getEditableText(el) {
    if (!el) return '';
    if (el.tagName === 'TEXTAREA' || el.tagName === 'INPUT') {
      return String(el.value || '').trim();
    }
    if (el.classList && el.classList.contains('ql-blank')) {
      const rawBlank = String(el.textContent || '').replace(/\u200b/g, '').trim();
      if (!rawBlank) return '';
    }
    const raw = typeof el.innerText === 'string' ? el.innerText : (el.textContent || '');
    return String(raw).replace(/\u200b/g, '').replace(/\r\n/g, '\n').trim();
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
      // Prefer Selection + execCommand('insertText') so Quill/Angular's internal Delta stays in sync
      // and clears the editor cleanly after submit (avoids stale prompt text left in the composer).
      try {
        const sel = typeof window.getSelection === 'function' ? window.getSelection() : null;
        if (sel && typeof document.createRange === 'function' && typeof document.execCommand === 'function') {
          const range = document.createRange();
          range.selectNodeContents(el);
          sel.removeAllRanges();
          sel.addRange(range);
          document.execCommand('delete', false);
          const inserted = document.execCommand('insertText', false, text);
          if (inserted && normalizeForCompare(getEditableText(el)) === normalizeForCompare(text)) {
            return true;
          }
        }
      } catch {
        // fall through to DOM fallback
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

  const GEMINI_STOP_QUERY = [
    'button[aria-label*="Stop response" i]',
    'button[aria-label*="Stop generating" i]',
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
    '.response-footer',
    '.buttons-container',
    'mat-icon',
    'button',
  ].join(', ');

  function cleanButtonLabel(btn) {
    if (!btn) return '';
    try {
      const clone = btn.cloneNode(true);
      clone.querySelectorAll('mat-icon, .google-symbols, .material-symbols-outlined, .material-icons').forEach(n => n.remove());
      const txt = (clone.textContent || '').replace(/\s+/g, ' ').trim();
      if (txt) return txt;
    } catch {
      // fall through
    }
    return String(btn.getAttribute('aria-label') || '').replace(/\s+/g, ' ').trim();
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

  registerAdapter('gemini', {
    label: 'Gemini Web',
    matchesHost(host) {
      return host === 'gemini.google.com' || host.endsWith('.gemini.google.com');
    },
    findStopButton(doc) {
      const root = doc || document;
      const nodes = root.querySelectorAll(GEMINI_STOP_QUERY);
      for (const n of nodes) {
        const btn = n.tagName === 'BUTTON' ? n : n.closest('button');
        if (btn && !btn.closest('#rebound-autocontinue-host') && isVisible(btn)) return btn;
      }
      const sendBtns = root.querySelectorAll('button.send-button, button[aria-label*="Send" i], button[aria-label*="Envoyer" i]');
      for (const sendBtn of sendBtns) {
        if (sendBtn.closest('#rebound-autocontinue-host') || !isVisible(sendBtn)) continue;
        const lbl = `${sendBtn.getAttribute('aria-label') || ''} ${cleanButtonLabel(sendBtn)}`;
        const ascii = lbl.normalize ? lbl.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : lbl;
        if (/\b(feedback|commentaire|signaler)\b/i.test(ascii)) continue;
        if (/\b(stop|arreter|interrompre)\b/i.test(ascii)) return sendBtn;
        const iconTxt = (sendBtn.querySelector('mat-icon, .google-symbols')?.textContent || '').trim();
        if (/^stop(_circle)?$/i.test(iconTxt)) return sendBtn;
        if (sendBtn.querySelector('.stop-icon, [class*="stop-icon"], svg rect')) return sendBtn;
      }
      return null;
    },
    isGenerating(doc) {
      const root = doc || document;
      if (this.findStopButton(root)) return true;
      const busyNodes = root.querySelectorAll(
        'model-response [aria-busy="true"], model-response mat-progress-bar, bard-avatar[is-loading="true"], .response-streaming, [data-streaming="true"]'
      );
      for (const n of busyNodes) {
        if (!n.closest('#rebound-autocontinue-host') && isVisible(n)) return true;
      }
      return false;
    },
    findModelTurns(doc) {
      const root = doc || document;
      const strategies = [
        () => [...root.querySelectorAll('model-response')],
        () => [...root.querySelectorAll('message-content.model-response-text, .model-response-text')],
        () => [...root.querySelectorAll('[data-message-author-role="model"], [data-turn-role="model"]')],
      ];
      for (const fn of strategies) {
        const list = fn().filter(el => el && el.isConnected);
        if (list.length) return list;
      }
      return [];
    },
    extractTurnText(turnEl) {
      if (!turnEl) return '';
      const clone = turnEl.cloneNode(true);
      clone.querySelectorAll(GEMINI_CHROME_STRIP).forEach(n => n.remove());
      clone.querySelectorAll('br').forEach(br => br.replaceWith('\n'));
      return (clone.textContent || '').trim();
    },
    findContinueButton(doc) {
      const root = doc || document;
      const turns = this.findModelTurns(root);
      const lastTurn = turns.length ? turns[turns.length - 1] : null;
      const excluded = '#rebound-autocontinue-host, [role="dialog"], mat-dialog-container, [class*="consent"], [class*="cookie"], nav, header, aside';
      const isInEarlierTurn = el => {
        if (!lastTurn || turns.length <= 1) return false;
        const ownerTurn = el.closest('model-response, message-content.model-response-text, .model-response-text, [data-message-author-role="model"], [data-turn-role="model"]');
        return Boolean(ownerTurn && ownerTurn !== lastTurn && !lastTurn.contains(ownerTurn));
      };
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
      const excluded = '#rebound-autocontinue-host, [role="dialog"], mat-dialog-container, [class*="feedback"], [class*="rating"], [class*="thumbs"], [class*="consent"], [class*="cookie"], nav, header, aside, message-actions';
      const isInEarlierTurn = el => {
        if (!lastTurn || turns.length <= 1) return false;
        const ownerTurn = el.closest('model-response, message-content.model-response-text, .model-response-text, [data-message-author-role="model"], [data-turn-role="model"]');
        return Boolean(ownerTurn && ownerTurn !== lastTurn && !lastTurn.contains(ownerTurn));
      };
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
      for (let sIdx = 0; sIdx < scopes.length; sIdx++) {
        const scope = scopes[sIdx];
        const inLastTurnScope = Boolean(lastTurn) && sIdx < 2;
        const btns = [...scope.querySelectorAll('button:not([disabled]), [role="button"]:not([aria-disabled="true"])')].filter(isVisible);
        for (const b of btns) {
          if (seen.has(b)) continue;
          seen.add(b);
          if (b.closest(excluded) || b.getAttribute('aria-disabled') === 'true' || isInEarlierTurn(b)) continue;
          const lbl = cleanButtonLabel(b);
          const allowBareYes = inLastTurnScope && !hasNegativeSiblingButton(b);
          if (isConfirmButtonLabel(lbl, allowBareYes)) {
            return b;
          }
        }
      }
      return null;
    },
    findAllowButton(doc) {
      const root = doc || document;
      const turns = this.findModelTurns(root);
      const lastTurn = turns.length ? turns[turns.length - 1] : null;
      const excluded = '#rebound-autocontinue-host, [class*="feedback"], [class*="rating"], [class*="thumbs"], [class*="consent"], [class*="cookie"], [id*="consent"], [id*="cookie"], nav, header, aside, message-actions, pre, code';
      const isInEarlierTurn = el => {
        if (!lastTurn || turns.length <= 1) return false;
        const ownerTurn = el.closest('model-response, message-content.model-response-text, .model-response-text, [data-message-author-role="model"], [data-turn-role="model"]');
        return Boolean(ownerTurn && ownerTurn !== lastTurn && !lastTurn.contains(ownerTurn));
      };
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
      // 4. Main content fallback
      const mainEl = root.querySelector('main');
      if (mainEl) scopes.push(mainEl);
      if (!scopes.length) scopes.push(root);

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
          const lbl = cleanButtonLabel(b);
          const hasCtx = hasRefusalSiblingButton(b) || isToolPermissionContextText(ctxText);
          const score = isAllowButtonLabel(lbl, hasCtx);
          if (score > bestScore) {
            bestScore = score;
            bestBtn = b;
          }
        }
      }
      return bestBtn;
    },
    findRetryButton(doc) {
      const root = doc || document;
      const btns = [...root.querySelectorAll('button:not([disabled])')].filter(isVisible);
      return btns.find(b => {
        if (b.closest('#rebound-autocontinue-host') || b.getAttribute('aria-disabled') === 'true') return false;
        const txt = cleanButtonLabel(b);
        const ascii = txt.normalize ? txt.normalize('NFD').replace(/[\u0300-\u036f]/g, '') : txt;
        return /^(retry|reessayer|try again)$/i.test(ascii);
      }) || null;
    },
    detectErrorText(doc) {
      const root = doc || document;
      const selectors = [
        '.error-message',
        '[role="alert"]',
        'snack-bar-container',
        '.response-error',
        '[class*="error-banner"]',
      ];
      for (const sel of selectors) {
        for (const el of root.querySelectorAll(sel)) {
          if (el.closest('#rebound-autocontinue-host')) continue;
          if (!isVisible(el)) continue;
          const txt = (el.textContent || '').trim();
          if (isTransientErrorText(txt)) return txt;
        }
      }
      return '';
    },
    findComposer(doc) {
      const root = doc || document;
      const selectors = [
        'rich-textarea .ql-editor[contenteditable="true"]',
        '.ql-editor[contenteditable="true"][role="textbox"]',
        'div[contenteditable="true"][role="textbox"]',
        'div[contenteditable="true"][aria-label*="prompt" i]',
        'div[contenteditable="true"][aria-label*="Gemini" i]',
        'textarea[aria-label*="prompt" i]',
      ];
      for (const sel of selectors) {
        const el = [...root.querySelectorAll(sel)].find(e => !e.closest('#rebound-autocontinue-host') && isVisible(e));
        if (el) return el;
      }
      return null;
    },
    findSendButton(doc) {
      const root = doc || document;
      const selectors = [
        'button.send-button:not([disabled])',
        'button[aria-label*="Send message" i]:not([disabled])',
        'button[aria-label*="Envoyer" i]:not([disabled])',
        'button[aria-label="Send"]:not([disabled])',
        'button[aria-label*="Submit" i]:not([disabled])',
      ];
      for (const sel of selectors) {
        const btn = [...root.querySelectorAll(sel)].find(b => {
          if (b.closest('#rebound-autocontinue-host') || !isVisible(b)) return false;
          if (b.getAttribute('aria-disabled') === 'true') return false;
          const lbl = `${b.getAttribute('aria-label') || ''} ${cleanButtonLabel(b)}`;
          return !/\b(stop|arr\u00eat|interrompre|feedback|commentaire|signaler)\b/i.test(lbl);
        });
        if (btn) return btn;
      }
      const sendIcons = root.querySelectorAll('mat-icon[fonticon="send"], mat-icon[data-mat-icon-name="send"]');
      for (const ico of sendIcons) {
        const btn = ico.closest('button:not([disabled])');
        if (!btn || btn.closest('#rebound-autocontinue-host') || !isVisible(btn)) continue;
        if (btn.getAttribute('aria-disabled') === 'true') continue;
        return btn;
      }
      return null;
    },
    async submitPrompt(doc, text, opts) {
      const root = doc || document;
      const allowNonEmpty = Boolean(opts && opts.allowNonEmpty);
      if (this.isGenerating(root)) return { ok: false, reason: 'Model is currently generating' };
      const composer = this.findComposer(root);
      if (!composer) return { ok: false, reason: 'Chat composer not found' };
      const existing = getEditableText(composer);
      if (!allowNonEmpty && existing) {
        // Never overwrite text already in the composer (user typing or stale unsent draft).
        return { ok: false, reason: 'Composer not empty' };
      }
      if (!setEditableValue(composer, text)) {
        return { ok: false, reason: 'Failed to write prompt into composer' };
      }
      if (
        normalizeForCompare(getEditableText(composer)) !== normalizeForCompare(text) &&
        typeof window !== 'undefined' &&
        typeof window.__reboundCdpSend === 'function'
      ) {
        try {
          if (typeof composer.focus === 'function') composer.focus();
          const sel = typeof window.getSelection === 'function' ? window.getSelection() : null;
          if (sel && typeof document.createRange === 'function') {
            const range = document.createRange();
            range.selectNodeContents(composer);
            sel.removeAllRanges();
            sel.addRange(range);
          }
          await window.__reboundCdpSend({ type: 'CDP_INSERT_TEXT', text });
        } catch {
          // ignore CDP insert error and continue with DOM value
        }
      }
      let sendBtn = null;
      const deadline = Date.now() + 1200;
      while (Date.now() < deadline) {
        await bgSleep(35);
        if (this.isGenerating(root)) return { ok: true };
        sendBtn = this.findSendButton(root);
        if (sendBtn) break;
      }
      if (this.isGenerating(root)) return { ok: true };
      if (sendBtn) {
        sendBtn.click();
        const confirmEnd = Date.now() + 850;
        while (Date.now() < confirmEnd) {
          await bgSleep(45);
          if (this.isGenerating(root) || !getEditableText(composer)) {
            return { ok: true };
          }
        }
      }
      // Fallback 1: focus composer and dispatch synthetic Enter key sequence.
      if (typeof composer.focus === 'function') composer.focus();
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
      const enterEnd = Date.now() + 650;
      while (Date.now() < enterEnd) {
        await bgSleep(45);
        if (this.isGenerating(root) || !getEditableText(composer)) {
          return { ok: true };
        }
      }
      // Fallback 2: trusted CDP Input.dispatchKeyEvent(Enter) — works even in background tabs without stealing focus.
      if (typeof window !== 'undefined' && typeof window.__reboundCdpSend === 'function') {
        if (typeof composer.focus === 'function') composer.focus();
        await window.__reboundCdpSend({ type: 'CDP_DISPATCH_ENTER', ctrlKey: false }).catch(() => {});
        const cdpEnd = Date.now() + 750;
        while (Date.now() < cdpEnd) {
          await bgSleep(45);
          if (this.isGenerating(root) || !getEditableText(composer)) {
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

  function formatPillSummary(st) {
    const s = st || {};
    const max = Number(s.maxConsecutive || DEFAULT_CONFIG.maxConsecutive);
    const count = Number(s.consecutiveCount || 0);
    if (!s.enabled) {
      return {
        label: 'Rebound · Auto OFF',
        shortState: '',
        quickAction: 'ON',
        tooltip: s.statusReason ? `Auto-Continue OFF — ${s.statusReason}` : 'Auto-Continue OFF — click ON to enable',
      };
    }
    const shortState = s.status === 'allowing'
      ? 'Allow'
      : s.status === 'generating'
        ? 'Live'
        : s.status === 'mcp_busy'
          ? 'Busy'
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
      label: `Rebound · Auto (${count}/${max})`,
      shortState,
      quickAction: 'STOP',
      tooltip: s.statusReason
        ? `Auto-Continue ON (${count}/${max}) — ${s.statusReason}`
        : `Auto-Continue ON (${count}/${max})`,
    };
  }

  // ---- Browser Runtime & Floating Shadow DOM Cockpit (per-tab, OFF by default) ----

  function mountAutoContinueUI(adapter) {
    const docRoot = document.documentElement;
    const existingVer = docRoot && docRoot.dataset ? docRoot.dataset.reboundAcVersion : '';
    const existingOwner = docRoot && docRoot.dataset ? docRoot.dataset.reboundAcOwner : '';
    if (existingOwner && existingVer === AUTOCONTINUE_VERSION && document.getElementById('rebound-autocontinue-host')) {
      return;
    }
    if (window.__reboundAutoContinueMounted && window.__reboundAutoContinueVersion === AUTOCONTINUE_VERSION) return;
    if (typeof window.__reboundAutoContinueUnmount === 'function') {
      try { window.__reboundAutoContinueUnmount(); } catch { /* ignore */ }
    }
    const instanceId = `ac_${Date.now()}_${Math.random().toString(16).slice(2, 8)}`;
    // Notify any instance running in another JS world (Extension ISOLATED vs CDP MAIN) to unmount cleanly.
    try {
      document.dispatchEvent(new CustomEvent('rebound-autocontinue-takeover', { detail: { instanceId, version: AUTOCONTINUE_VERSION } }));
    } catch { /* ignore */ }
    if (docRoot && docRoot.dataset) {
      docRoot.dataset.reboundAcOwner = instanceId;
      docRoot.dataset.reboundAcVersion = AUTOCONTINUE_VERSION;
    }
    window.__reboundAutoContinueMounted = true;
    window.__reboundAutoContinueVersion = AUTOCONTINUE_VERSION;

    const state = {
      enabled: false, // Always starts OFF per tab
      autoAllow: DEFAULT_CONFIG.autoAllow,
      continueMode: DEFAULT_CONFIG.continueMode,
      promptPreset: DEFAULT_CONFIG.promptPreset,
      maxConsecutive: DEFAULT_CONFIG.maxConsecutive,
      maxRetries: DEFAULT_CONFIG.maxRetries,
      maxAutoAllows: DEFAULT_CONFIG.maxAutoAllows,
      settleMs: DEFAULT_CONFIG.settleMs,
      allowSettleMs: DEFAULT_CONFIG.allowSettleMs,
      cooldownMs: DEFAULT_CONFIG.cooldownMs,
      allowCooldownMs: DEFAULT_CONFIG.allowCooldownMs,
      customPrompt: '',
      consecutiveCount: 0,
      consecutiveRetries: 0,
      allowCount: 0,
      status: 'off', // off | watching | generating | allowing | waiting | sent | stopped | done
      statusReason: '',
      drawerOpen: false,
      inFlight: false,
      lastActionAt: 0,
      lastAllowAt: 0,
      lastComposerInputAt: 0,
      composerDraftArmed: false,
      lastSubmittedPrompt: '',
      lastUrl: location.href,
      groundTruth: null,
      previousTexts: [],
      log: [],
    };

    async function fetchGroundTruth() {
      if (typeof window.__reboundCdpSend !== 'function') return null;
      try {
        const resp = await window.__reboundCdpSend({ type: 'GET_AUTOCONTINUE_GROUND_TRUTH' });
        if (resp && resp.ok && resp.groundTruth && typeof resp.groundTruth === 'object') {
          state.groundTruth = resp.groundTruth;
          return resp.groundTruth;
        }
      } catch {
        // ignore bridge errors; fall back to DOM + protocol tags
      }
      return null;
    }

    const seenTurnKeys = new Set();
    const clickedAllowButtons = new WeakMap();
    let lastProcessedEl = null;
    let lastProcessedRaw = '';
    let pendingSettleSig = '';
    let pendingSettleDueAt = 0;
    let pendingAllowDueAt = 0;
    let settleTimer = null;
    let allowTimer = null;
    let mutationTimer = null;
    let watchTimer = null;
    let observer = null;

    function addLog(kind, label, ok) {
      state.log.unshift({ ts: new Date().toLocaleTimeString(), kind, label, ok: ok !== false });
      if (state.log.length > 25) state.log.length = 25;
      render();
    }

    function clearTimers() {
      pendingSettleDueAt = 0;
      pendingAllowDueAt = 0;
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
      const turns = adapter.findModelTurns(document);
      turns.forEach((el, idx) => {
        const txt = adapter.extractTurnText(el);
        if (txt) seenTurnKeys.add(`${idx}:${fnv1aHex(txt)}`);
      });
    }

    function stopNow(reason, isErr) {
      state.enabled = false;
      state.inFlight = false;
      state.status = 'stopped';
      state.statusReason = reason || 'Stopped by user';
      clearTimers();
      disconnectObserver();
      addLog('stop', state.statusReason, !isErr);
      render();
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

    function setEnabled(next) {
      const want = Boolean(next);
      if (want === state.enabled) return;
      state.enabled = want;
      clearTimers();
      if (want) {
        state.consecutiveCount = 0;
        state.consecutiveRetries = 0;
        state.allowCount = 0;
        state.previousTexts = [];
        state.status = 'watching';
        state.statusReason = 'Watching for turn end';
        lastProcessedEl = null;
        lastProcessedRaw = '';
        const compNow = adapter.findComposer(document);
        const draftNow = compNow ? getEditableText(compNow) : '';
        state.composerDraftArmed = Boolean(draftNow && !isStaleAutoContinueText(draftNow, '', state.lastSubmittedPrompt));
        // Allow immediate evaluation of the currently visible last turn (e.g. already showing a "Yes, Please" or continue cue).
        const turnsNow = adapter.findModelTurns(document);
        if (turnsNow.length) {
          const li = turnsNow.length - 1;
          const lt = adapter.extractTurnText(turnsNow[li]);
          if (lt) seenTurnKeys.delete(`${li}:${fnv1aHex(lt)}`);
        }
        connectObserver();
        addLog('info', `Enabled on ${adapter.label} (max ${state.maxConsecutive})`, true);
        evaluatePage().catch(() => {});
      } else {
        state.status = 'off';
        state.statusReason = '';
        disconnectObserver();
        addLog('info', 'Paused by user', true);
      }
      render();
    }

    async function evaluatePage() {
      if (!state.enabled || state.inFlight) return;

      if (location.href !== state.lastUrl) {
        const prevUrl = state.lastUrl;
        state.lastUrl = location.href;
        if (!isNewChatUrlTransition(prevUrl, state.lastUrl)) {
          state.consecutiveCount = 0;
          state.consecutiveRetries = 0;
          state.allowCount = 0;
          state.previousTexts = [];
          snapshotCurrentTurns();
          render();
          return;
        }
      }

      // 1. Check Allow / Autoriser permission buttons FIRST — they often appear MID-TURN while isGenerating is true.
      if (state.autoAllow && typeof adapter.findAllowButton === 'function') {
        const allowBtn = adapter.findAllowButton(document);
        const lastClicked = allowBtn ? Number(clickedAllowButtons.get(allowBtn) || 0) : 0;
        const freshBtn = Boolean(allowBtn && (!lastClicked || Date.now() - lastClicked > 3000));
        if (freshBtn) {
          if (state.allowCount >= state.maxAutoAllows) {
            stopNow(`Auto-stopped: max_auto_allows_reached (${state.maxAutoAllows})`, true);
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

      const generating = adapter.isGenerating(document);
      if (generating) {
        pendingSettleDueAt = 0;
        if (settleTimer) {
          clearTimeout(settleTimer);
          settleTimer = null;
        }
        if (state.status !== 'generating') {
          state.status = 'generating';
          state.statusReason = 'Model responding...';
          render();
        }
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

      const compForSkip = adapter.findComposer(document);
      const hasArmedDraft = Boolean(
        state.composerDraftArmed &&
        compForSkip &&
        !isStaleAutoContinueText(getEditableText(compForSkip), '', state.lastSubmittedPrompt)
      );

      // O(1) idle skip when nothing changed and no continue/confirm/retry control, busy MCP job, or armed draft is pending
      if (
        state.status !== 'mcp_busy' &&
        !continueBtn &&
        !confirmBtn &&
        !retryBtn &&
        !errorText &&
        !hasArmedDraft &&
        lastTurn === lastProcessedEl &&
        rawText === lastProcessedRaw
      ) {
        return;
      }

      const cleanText = lastTurn ? adapter.extractTurnText(lastTurn) : '';
      const turnKey = `${lastIdx}:${fnv1aHex(cleanText)}`;

      if (
        state.status !== 'mcp_busy' &&
        !continueBtn &&
        !confirmBtn &&
        !retryBtn &&
        !errorText &&
        !hasArmedDraft &&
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
      const currentSig = `${lastIdx}:${fnv1aHex(cleanText)}:${Boolean(continueBtn)}:${Boolean(confirmBtn)}:${Boolean(retryBtn)}`;
      if (!settleTimer || pendingSettleSig !== currentSig) {
        if (settleTimer) clearTimeout(settleTimer);
        pendingSettleSig = currentSig;
        pendingSettleDueAt = Date.now() + state.settleMs;
        if (state.status !== 'mcp_busy') {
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
      if (!state.enabled || !state.autoAllow || state.inFlight) return;
      if (typeof adapter.findAllowButton !== 'function') return;
      const allowBtn = adapter.findAllowButton(document);
      if (!allowBtn) return;
      const lastClicked = Number(clickedAllowButtons.get(allowBtn) || 0);
      if (lastClicked && Date.now() - lastClicked <= 3000) return;
      if (state.allowCount >= state.maxAutoAllows) {
        stopNow(`Auto-stopped: max_auto_allows_reached (${state.maxAutoAllows})`, true);
        return;
      }
      const btnLabel = cleanButtonLabel(allowBtn) || 'Allow';
      state.inFlight = true;
      try {
        clickedAllowButtons.set(allowBtn, Date.now());
        state.lastAllowAt = Date.now();
        state.allowCount += 1;
        allowBtn.click();
        state.status = 'allowing';
        state.statusReason = `Allowed "${btnLabel}" (#${state.allowCount})`;
        addLog('allow', `Allowed "${btnLabel}" (#${state.allowCount})`, true);
      } finally {
        state.inFlight = false;
        render();
      }
    }

    async function actAfterSettle() {
      if (!state.enabled || state.inFlight) return;
      if (adapter.isGenerating(document)) {
        pendingSettleSig = '';
        state.status = 'generating';
        state.statusReason = 'Model responding...';
        render();
        return;
      }

      const turns = adapter.findModelTurns(document);
      const lastIdx = turns.length - 1;
      const lastTurn = lastIdx >= 0 ? turns[lastIdx] : null;
      const rawText = lastTurn ? (lastTurn.textContent || '') : '';
      const cleanText = lastTurn ? adapter.extractTurnText(lastTurn) : '';
      const turnKey = `${lastIdx}:${fnv1aHex(cleanText)}`;
      const continueBtn = adapter.findContinueButton(document);
      const confirmBtn = typeof adapter.findConfirmButton === 'function' ? adapter.findConfirmButton(document) : null;
      const retryBtn = adapter.findRetryButton(document);
      const errorText = adapter.detectErrorText(document);
      const settledSig = `${lastIdx}:${fnv1aHex(cleanText)}:${Boolean(continueBtn)}:${Boolean(confirmBtn)}:${Boolean(retryBtn)}`;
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

      const groundTruth = await fetchGroundTruth();
      const snapshot = {
        isGenerating: false,
        hasContinueButton: Boolean(continueBtn),
        hasConfirmButton: Boolean(confirmBtn),
        hasRetryButton: Boolean(retryBtn),
        errorText,
        lastTurnText: cleanText,
        groundTruth,
      };
      const decision = classifyTurnState(snapshot, {
        previousTexts: state.previousTexts,
        consecutiveCount: state.consecutiveCount,
        consecutiveRetries: state.consecutiveRetries,
        maxConsecutive: state.maxConsecutive,
        maxRetries: state.maxRetries,
        continueMode: state.continueMode,
      });

      const compNow = adapter.findComposer(document);
      const rawComposerDraft = compNow ? getEditableText(compNow) : '';
      const hasUserDraft = Boolean(rawComposerDraft && !isStaleAutoContinueText(rawComposerDraft, '', state.lastSubmittedPrompt));
      if (!hasUserDraft) state.composerDraftArmed = false;

      let effectiveDecision = decision;
      if (hasUserDraft && state.composerDraftArmed && decision.state === 'done') {
        effectiveDecision = { state: 'needs_continue_prompt', action: 'send_prompt', reason: 'queued_composer_draft' };
      } else if (hasUserDraft && (decision.action === 'click_continue' || decision.action === 'click_confirm')) {
        effectiveDecision = { state: 'needs_continue_prompt', action: 'send_prompt', reason: `${decision.reason}+composer_draft` };
      }

      if (effectiveDecision.action === 'wait') {
        state.status = effectiveDecision.state === 'mcp_busy' ? 'mcp_busy' : 'watching';
        state.statusReason = effectiveDecision.reason;
        render();
        return;
      }

      if (effectiveDecision.action === 'stop') {
        lastProcessedEl = lastTurn;
        lastProcessedRaw = rawText;
        if (cleanText) seenTurnKeys.add(turnKey);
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
          render();
          return;
        }
        stopNow(`Auto-stopped: ${effectiveDecision.reason}`, true);
        return;
      }

      // If the user is actively typing in the composer right now, wait briefly before grabbing & appending their draft.
      if (
        hasUserDraft &&
        (effectiveDecision.action === 'send_prompt' || effectiveDecision.action === 'send_retry') &&
        state.lastComposerInputAt &&
        Date.now() - state.lastComposerInputAt < 1800
      ) {
        state.status = 'waiting';
        state.statusReason = 'Waiting for composer input to pause...';
        render();
        settleTimer = setTimeout(() => {
          settleTimer = null;
          actAfterSettle().catch(() => {});
        }, 1200);
        return;
      }

      state.inFlight = true;
      try {
        if (effectiveDecision.action === 'click_retry' && retryBtn) {
          state.consecutiveRetries += 1;
          state.lastActionAt = Date.now();
          retryBtn.click();
          state.status = 'sent';
          state.statusReason = `Retry #${state.consecutiveRetries}/${state.maxRetries}`;
          addLog('retry', `Clicked Retry (${state.consecutiveRetries}/${state.maxRetries})`, true);
          return;
        }
        if (effectiveDecision.action === 'send_retry') {
          state.consecutiveRetries += 1;
          state.lastActionAt = Date.now();
          const basePrompt = buildContinuationPrompt(snapshot, state, state.consecutiveCount + 1);
          const merged = mergePromptWithComposerDraft(basePrompt, rawComposerDraft, state.lastSubmittedPrompt);
          const sendRes = await adapter.submitPrompt(document, merged.text, { allowNonEmpty: true });
          const sentOk = Boolean(sendRes && (sendRes === true || sendRes.ok));
          if (sentOk) {
            state.lastSubmittedPrompt = merged.text;
            state.composerDraftArmed = false;
            state.status = 'sent';
            state.statusReason = merged.mergedDraft
              ? `Retry prompt #${state.consecutiveRetries}/${state.maxRetries} (+ composer text)`
              : `Retry prompt #${state.consecutiveRetries}/${state.maxRetries}`;
            addLog('retry', merged.mergedDraft
              ? `Sent retry prompt + composer text (${state.consecutiveRetries}/${state.maxRetries})`
              : `Sent retry prompt (${state.consecutiveRetries}/${state.maxRetries})`, true);
          } else {
            stopNow((sendRes && sendRes.reason) || 'Could not submit retry prompt', true);
          }
          return;
        }
        if (effectiveDecision.action === 'click_continue' && continueBtn) {
          state.consecutiveCount += 1;
          state.consecutiveRetries = 0;
          state.lastActionAt = Date.now();
          if (cleanText) {
            state.previousTexts.push(cleanText);
            if (state.previousTexts.length > 6) state.previousTexts.shift();
            seenTurnKeys.add(turnKey);
          }
          lastProcessedEl = lastTurn;
          lastProcessedRaw = rawText;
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
          state.lastActionAt = Date.now();
          if (cleanText) {
            state.previousTexts.push(cleanText);
            if (state.previousTexts.length > 6) state.previousTexts.shift();
            seenTurnKeys.add(turnKey);
          }
          lastProcessedEl = lastTurn;
          lastProcessedRaw = rawText;
          confirmBtn.click();
          state.status = 'sent';
          state.statusReason = `Clicked "${btnLabel}" #${state.consecutiveCount}/${state.maxConsecutive}`;
          addLog('continue', `Clicked "${btnLabel}" (${state.consecutiveCount}/${state.maxConsecutive})`, true);
          return;
        }
        if (effectiveDecision.action === 'send_prompt') {
          const nextNum = state.consecutiveCount + 1;
          const basePrompt = buildContinuationPrompt(snapshot, state, nextNum);
          const merged = mergePromptWithComposerDraft(basePrompt, rawComposerDraft, state.lastSubmittedPrompt);
          const sendRes = await adapter.submitPrompt(document, merged.text, { allowNonEmpty: true });
          const sentOk = Boolean(sendRes && (sendRes === true || sendRes.ok));
          if (!sentOk) {
            if (adapter.isGenerating(document)) {
              state.status = 'generating';
              state.statusReason = 'Model responding...';
              return;
            }
            stopNow((sendRes && sendRes.reason) || 'Could not submit continuation prompt', true);
            return;
          }
          state.lastSubmittedPrompt = merged.text;
          state.composerDraftArmed = false;
          state.consecutiveCount = nextNum;
          state.consecutiveRetries = 0;
          state.lastActionAt = Date.now();
          if (cleanText) {
            state.previousTexts.push(cleanText);
            if (state.previousTexts.length > 6) state.previousTexts.shift();
            seenTurnKeys.add(turnKey);
          }
          lastProcessedEl = lastTurn;
          lastProcessedRaw = rawText;
          state.status = 'sent';
          state.statusReason = merged.mergedDraft
            ? `Auto-continued #${state.consecutiveCount}/${state.maxConsecutive} (+ composer text)`
            : `Auto-continued #${state.consecutiveCount}/${state.maxConsecutive} (${effectiveDecision.reason})`;
          addLog('continue', merged.mergedDraft
            ? `Auto-continued #${state.consecutiveCount} + composer text (${effectiveDecision.reason})`
            : `Auto-continued #${state.consecutiveCount} (${effectiveDecision.reason})`, true);
        }
      } finally {
        state.inFlight = false;
        render();
      }
    }

    // Track user typing inside the chat composer & reset counters on manual submit
    const onDocInput = ev => {
      if (!ev.isTrusted || state.inFlight) return;
      const target = ev.target;
      if (!target || target === host || (target.closest && target.closest('#rebound-autocontinue-host'))) return;
      const composer = adapter.findComposer(document);
      if (!composer || (target !== composer && !composer.contains(target))) return;
      state.lastComposerInputAt = Date.now();
      const draft = getEditableText(composer);
      if (!draft) {
        state.composerDraftArmed = false;
      } else if (state.enabled && adapter.isGenerating(document)) {
        state.composerDraftArmed = true;
      }
    };
    const onDocKeydown = ev => {
      if (!ev.isTrusted || state.inFlight || ev.key !== 'Enter' || ev.shiftKey) return;
      const target = ev.target;
      if (!target || target === host || (target.closest && target.closest('#rebound-autocontinue-host'))) return;
      const composer = adapter.findComposer(document);
      if (!composer || (target !== composer && !composer.contains(target))) return;
      state.composerDraftArmed = false;
      state.consecutiveCount = 0;
      state.consecutiveRetries = 0;
      state.allowCount = 0;
      state.previousTexts = [];
    };
    const onDocClick = ev => {
      if (ev.isTrusted && !state.inFlight && ev.target && ev.target.closest && ev.target.closest('button.send-button')) {
        state.composerDraftArmed = false;
        state.consecutiveCount = 0;
        state.consecutiveRetries = 0;
        state.allowCount = 0;
        state.previousTexts = [];
      }
    };
    document.addEventListener('input', onDocInput, true);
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
      * { box-sizing: border-box; }
      .wrap { position: fixed; right: 18px; bottom: 18px; z-index: 2147482900; display: flex; flex-direction: column; align-items: flex-end; gap: 8px; }
      .pill { display: inline-flex; align-items: center; gap: 7px; padding: 7px 12px; border-radius: 999px; background: #141923; border: 1px solid #2b3547; color: #e6edf3; font-size: 12px; font-weight: 600; cursor: pointer; box-shadow: 0 8px 24px rgba(0,0,0,0.42); user-select: none; }
      .pill:hover { border-color: #4f8cff; }
      .pill-icos { display: inline-flex; align-items: center; }
      .pill-ico { width: 16px; height: 16px; border-radius: 4px; object-fit: contain; flex-shrink: 0; background: rgba(255,255,255,0.06); }
      .pill-ico + .pill-ico { margin-left: -4px; box-shadow: 0 0 0 1.5px #141923; }
      .proj-strip { display: flex; flex-wrap: wrap; gap: 5px; }
      .proj-chip { display: inline-flex; align-items: center; gap: 5px; padding: 3px 8px; border-radius: 999px; background: #0e131d; border: 1px solid #243044; font-size: 11px; color: #e2e8f0; max-width: 100%; }
      .proj-chip-ico { width: 14px; height: 14px; border-radius: 3px; object-fit: contain; flex-shrink: 0; }
      .proj-chip-name { font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 150px; }
      .dot { width: 8px; height: 8px; border-radius: 50%; background: #64748b; flex-shrink: 0; }
      .dot.on { background: #22c55e; box-shadow: 0 0 0 3px rgba(34,197,94,0.22); }
      .dot.busy { background: #3b82f6; box-shadow: 0 0 0 3px rgba(59,130,246,0.3); animation: pulse 1s infinite; }
      .dot.warn { background: #f59e0b; box-shadow: 0 0 0 3px rgba(245,158,11,0.25); }
      @keyframes pulse { 0%,100% { opacity: 1; } 50% { opacity: .45; } }
      .stop-mini { background: #dc2626; color: #fff; border: 0; border-radius: 999px; padding: 3px 9px; font-size: 11px; font-weight: 700; cursor: pointer; }
      .stop-mini:hover { background: #b91c1c; }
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
    const pill = document.createElement('div');
    pill.className = 'pill';
    wrap.append(drawer, pill);
    shadow.appendChild(wrap);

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

    function render() {
      const dotCls = !state.enabled
        ? ''
        : state.status === 'generating' || state.status === 'waiting' || state.status === 'allowing' || state.status === 'mcp_busy'
          ? 'busy'
          : state.status === 'stopped'
            ? 'warn'
            : 'on';
      const summary = formatPillSummary(state);
      const activeProjs = getActiveProjectsMeta();
      const projNamesTooltip = activeProjs.length ? ` [${activeProjs.map(p => p.name).join(', ')}]` : '';
      pill.title = summary.tooltip + projNamesTooltip;
      pill.replaceChildren();
      const dot = document.createElement('span');
      dot.className = 'dot ' + dotCls;
      pill.append(dot);
      const pillIcos = document.createElement('span');
      pillIcos.className = 'pill-icos';
      if (activeProjs.length) {
        for (const p of activeProjs.slice(0, 3)) {
          const img = makeIconImg(p.iconDataUrl || getDefaultIconSrc(), 'pill-ico', 16, p.folder || p.name);
          if (img) pillIcos.append(img);
        }
      } else {
        const defImg = makeIconImg(getDefaultIconSrc(), 'pill-ico', 16, 'rebound-mcp');
        if (defImg) pillIcos.append(defImg);
      }
      if (pillIcos.childElementCount) pill.append(pillIcos);
      const lbl = document.createElement('span');
      lbl.textContent = summary.label;
      pill.append(lbl);
      if (summary.shortState) {
        const tag = document.createElement('span');
        tag.className = 'state-tag';
        tag.textContent = '· ' + summary.shortState;
        pill.append(tag);
      }
      if (state.enabled) {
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

      drawer.hidden = !state.drawerOpen;
      if (!state.drawerOpen) return;
      // Preserve active form input focus while the user is typing in the drawer (heartbeat / state updates).
      const activeInDrawer = shadow.activeElement;
      if (
        activeInDrawer &&
        drawer.contains(activeInDrawer) &&
        (activeInDrawer.tagName === 'TEXTAREA' || activeInDrawer.tagName === 'INPUT')
      ) {
        const liveStatus = drawer.querySelector('[data-rebound-status-line]');
        if (liveStatus) {
          liveStatus.textContent = state.statusReason
            ? `Status: ${state.status} — ${state.statusReason} (${state.consecutiveCount}/${state.maxConsecutive})`
            : `Status: ${state.status} (${state.consecutiveCount}/${state.maxConsecutive})`;
        }
        return;
      }
      drawer.replaceChildren();

      const head = document.createElement('div');
      head.className = 'head';
      const title = document.createElement('div');
      title.className = 'title';
      const headSrc = activeProjs.length === 1
        ? (activeProjs[0].iconDataUrl || getDefaultIconSrc())
        : getDefaultIconSrc();
      const headImg = makeIconImg(headSrc, 'pill-ico', 17, activeProjs.length === 1 ? activeProjs[0].name : 'rebound-mcp');
      if (headImg) title.append(headImg);
      const tSpan = document.createElement('span');
      tSpan.textContent = 'Rebound Auto-Continue';
      const tBadge = document.createElement('span');
      tBadge.className = 'badge';
      tBadge.textContent = `${adapter.label} · v${AUTOCONTINUE_VERSION}`;
      title.append(tSpan, tBadge);
      const bClose = Object.assign(document.createElement('button'), { type: 'button', className: 'btn sm', textContent: '×' });
      bClose.addEventListener('click', () => { state.drawerOpen = false; render(); });
      head.append(title, bClose);
      drawer.append(head);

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
      togTxt.textContent = state.enabled ? 'Active on this tab' : 'Enable on this tab (OFF by default)';
      togLbl.append(togCb, togTxt);
      togRow.append(togLbl);
      if (state.enabled) {
        const bStop = Object.assign(document.createElement('button'), { type: 'button', className: 'btn danger sm', textContent: 'STOP' });
        bStop.addEventListener('click', () => stopNow('Stopped immediately by user', false));
        togRow.append(bStop);
      }
      ctrl.append(togRow);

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
      allowTxt.textContent = 'Auto-accept Allow / Autoriser prompts';
      allowLbl.append(allowCb, allowTxt);
      const allowCnt = document.createElement('span');
      allowCnt.className = 'muted';
      allowCnt.textContent = state.allowCount ? `${state.allowCount} accepted` : '';
      allowRow.append(allowLbl, allowCnt);
      ctrl.append(allowRow);

      const statusLine = document.createElement('div');
      statusLine.className = 'muted';
      statusLine.setAttribute('data-rebound-status-line', '1');
      statusLine.textContent = state.statusReason
        ? `Status: ${state.status} — ${state.statusReason} (${state.consecutiveCount}/${state.maxConsecutive})`
        : `Status: ${state.status} (${state.consecutiveCount}/${state.maxConsecutive})`;
      ctrl.append(statusLine);

      const gtLine = document.createElement('div');
      gtLine.className = 'muted';
      const gt = state.groundTruth;
      if (gt && Number(gt.connectedServers || 0) > 0) {
        const srv = Number(gt.connectedServers);
        const planTxt = gt.hasPlan
          ? `Plan ${gt.doneSteps || 0}/${gt.totalSteps || 0} done${gt.nextStepTitle ? ` (next: ${gt.nextStepTitle})` : ''}`
          : 'No active plan';
        gtLine.textContent = `MCP ground truth: ${srv} server${srv > 1 ? 's' : ''} · ${planTxt}`;
      } else if (typeof window.__reboundCdpSend === 'function') {
        gtLine.textContent = 'MCP ground truth: CDP bridge ready (no running MCP server)';
      } else {
        gtLine.textContent = 'Bridge: DOM + [REBOUND_DONE]/[REBOUND_ASK] tags';
      }
      ctrl.append(gtLine);

      if (activeProjs.length) {
        const strip = document.createElement('div');
        strip.className = 'proj-strip';
        for (const p of activeProjs) {
          const chip = document.createElement('span');
          chip.className = 'proj-chip';
          chip.title = p.folder || p.name;
          const img = makeIconImg(p.iconDataUrl || getDefaultIconSrc(), 'proj-chip-ico', 14, p.name);
          if (img) chip.append(img);
          const nm = document.createElement('span');
          nm.className = 'proj-chip-name';
          nm.textContent = p.name;
          chip.append(nm);
          strip.append(chip);
        }
        ctrl.append(strip);
      }

      const maxRow = document.createElement('div');
      maxRow.className = 'row';
      const maxLbl = document.createElement('span');
      maxLbl.className = 'muted';
      maxLbl.textContent = 'Max consecutive auto-continues';
      const maxInp = Object.assign(document.createElement('input'), {
        type: 'number',
        min: '1',
        max: '30',
        value: String(state.maxConsecutive),
      });
      maxInp.addEventListener('change', () => {
        const v = Math.max(1, Math.min(30, parseInt(maxInp.value, 10) || DEFAULT_CONFIG.maxConsecutive));
        state.maxConsecutive = v;
        maxInp.value = String(v);
        render();
      });
      maxRow.append(maxLbl, maxInp);
      ctrl.append(maxRow);

      const modeRow = document.createElement('div');
      modeRow.className = 'row';
      const modeLbl = document.createElement('span');
      modeLbl.className = 'muted';
      modeLbl.textContent = 'Continue mode';
      const modeSel = document.createElement('select');
      const optUntil = document.createElement('option');
      optUntil.value = 'until_done';
      optUntil.textContent = 'Until "All done" (default)';
      const optCues = document.createElement('option');
      optCues.value = 'cues_only';
      optCues.textContent = 'Only on continue cues';
      modeSel.append(optUntil, optCues);
      modeSel.value = state.continueMode || 'until_done';
      modeSel.addEventListener('change', () => {
        state.continueMode = modeSel.value === 'cues_only' ? 'cues_only' : 'until_done';
        if (state.enabled && state.continueMode === 'until_done') {
          lastProcessedEl = null;
          lastProcessedRaw = '';
          const turnsNow = adapter.findModelTurns(document);
          if (turnsNow.length) {
            const li = turnsNow.length - 1;
            const lt = adapter.extractTurnText(turnsNow[li]);
            if (lt) seenTurnKeys.delete(`${li}:${fnv1aHex(lt)}`);
          }
          evaluatePage().catch(() => {});
        }
        render();
      });
      modeRow.append(modeLbl, modeSel);
      ctrl.append(modeRow);

      const presetRow = document.createElement('div');
      presetRow.className = 'row';
      const presetLbl = document.createElement('span');
      presetLbl.className = 'muted';
      presetLbl.textContent = 'Default prompt style';
      const presetSel = document.createElement('select');
      const optGen = document.createElement('option');
      optGen.value = 'general';
      optGen.textContent = 'General (default)';
      const optDev = document.createElement('option');
      optDev.value = 'dev';
      optDev.textContent = 'Dev / Code';
      presetSel.append(optGen, optDev);
      presetSel.value = state.promptPreset || 'general';
      presetSel.addEventListener('change', () => {
        state.promptPreset = presetSel.value === 'dev' ? 'dev' : 'general';
        render();
      });
      presetRow.append(presetLbl, presetSel);
      ctrl.append(presetRow);

      const prLbl = document.createElement('span');
      prLbl.className = 'muted';
      prLbl.textContent = 'Custom continuation prompt (leave blank for smart contextual prompt)';
      const prTa = Object.assign(document.createElement('textarea'), {
        placeholder: 'Optional override prompt...',
        value: state.customPrompt,
      });
      prTa.addEventListener('input', () => { state.customPrompt = prTa.value; });
      ctrl.append(prLbl, prTa);

      const btnRow = document.createElement('div');
      btnRow.className = 'row';
      const bManual = Object.assign(document.createElement('button'), { type: 'button', className: 'btn primary sm', textContent: 'Continue once now' });
      bManual.addEventListener('click', async () => {
        const turns = adapter.findModelTurns(document);
        const lastTurn = turns[turns.length - 1];
        const gtNow = await fetchGroundTruth();
        const snap = { lastTurnText: lastTurn ? adapter.extractTurnText(lastTurn) : '', groundTruth: gtNow };
        const comp = adapter.findComposer(document);
        const draft = comp ? getEditableText(comp) : '';
        const basePrompt = buildContinuationPrompt(snap, state, state.consecutiveCount + 1);
        const merged = mergePromptWithComposerDraft(basePrompt, draft, state.lastSubmittedPrompt);
        const sendRes = await adapter.submitPrompt(document, merged.text, { allowNonEmpty: true });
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
        state.consecutiveCount = 0;
        state.consecutiveRetries = 0;
        state.allowCount = 0;
        state.previousTexts = [];
        render();
      });
      btnRow.append(bManual, bReset);
      ctrl.append(btnRow);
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
      state.drawerOpen = !state.drawerOpen;
      render();
      if (state.drawerOpen) {
        fetchGroundTruth().then(gt => { if (gt) render(); });
      }
    });

    snapshotCurrentTurns();
    render();
    fetchGroundTruth().then(gt => { if (gt) render(); });
    const onTakeover = ev => {
      const otherId = ev && ev.detail && ev.detail.instanceId;
      if (otherId && otherId !== instanceId) {
        unmountSelf();
      }
    };
    document.addEventListener('rebound-autocontinue-takeover', onTakeover);

    // Host-driven unthrottled CDP tick: keeps background tabs firing even when Chromium clamps page timers.
    const unsubCdpTick = typeof window.__reboundOnCdpTick === 'function'
      ? window.__reboundOnCdpTick(() => {
          if (docRoot && docRoot.dataset && docRoot.dataset.reboundAcOwner && docRoot.dataset.reboundAcOwner !== instanceId) {
            unmountSelf();
            return;
          }
          mountHost();
          if (!state.enabled || state.inFlight) return;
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
          evaluatePage().catch(() => {});
        })
      : () => {};

    // Lightweight host re-mount guard & background folder-icon sync (zero DOM polling when disabled)
    let gtTickCount = 0;
    const hostGuardTimer = setInterval(() => {
      if (docRoot && docRoot.dataset && docRoot.dataset.reboundAcOwner && docRoot.dataset.reboundAcOwner !== instanceId) {
        unmountSelf();
        return;
      }
      mountHost();
      gtTickCount++;
      if (gtTickCount % 5 === 0 && typeof window.__reboundCdpSend === 'function') {
        fetchGroundTruth().then(gt => { if (gt) render(); });
      }
      if (state.enabled && location.href !== state.lastUrl) {
        evaluatePage().catch(() => {});
      }
    }, 3000);

    function unmountSelf() {
      unsubCdpTick();
      clearTimers();
      disconnectObserver();
      clearInterval(hostGuardTimer);
      document.removeEventListener('input', onDocInput, true);
      document.removeEventListener('keydown', onDocKeydown, true);
      document.removeEventListener('click', onDocClick, true);
      document.removeEventListener('rebound-autocontinue-takeover', onTakeover);
      if (host.isConnected) host.remove();
      if (docRoot && docRoot.dataset && docRoot.dataset.reboundAcOwner === instanceId) {
        delete docRoot.dataset.reboundAcOwner;
        delete docRoot.dataset.reboundAcVersion;
      }
      window.__reboundAutoContinueMounted = false;
    }

    window.__reboundAutoContinueUnmount = unmountSelf;
  }

  function autoBoot() {
    if (typeof location === 'undefined' || typeof document === 'undefined') return false;
    const adapter = getAdapterForHost(location.hostname);
    if (!adapter) return false;
    if (document.readyState === 'loading' || !document.body) {
      document.addEventListener('DOMContentLoaded', () => mountAutoContinueUI(adapter), { once: true });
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
    hasExplicitCompletionCue,
    hasBlockingUserQuestion,
    isTransientErrorText,
    isNewChatUrlTransition,
    isConfirmButtonLabel,
    isAllowButtonLabel,
    isNonToolPermissionContext,
    isToolPermissionContextText,
    classifyTurnState,
    buildContinuationPrompt,
    isStaleAutoContinueText,
    mergePromptWithComposerDraft,
    formatPillSummary,
    autoBoot,
  };
});
