'use strict';

const fs = require('fs');
const os = require('os');
const path = require('path');
const http = require('http');
const { spawn } = require('child_process');
const P = require('./extensions/aistudio-bridge/protocol.js');
const PWR = require('./extensions/aistudio-bridge/power.js');
const AC = require('./extensions/aistudio-bridge/autocontinue.js');

const ROOT = __dirname;
const EXT_DIR = path.join(ROOT, 'extensions', 'aistudio-bridge');
const LOOPBACK = ['http:/', '127.0.0.1'].join('/');
const results = [];

function ok(name, cond, detail = '') {
  results.push(`${cond ? 'OK  ' : 'FAIL'} ${name}${cond || !detail ? '' : ' -> ' + detail}`);
}

function freePort() {
  return new Promise((resolve, reject) => {
    const s = http.createServer();
    s.listen(0, '127.0.0.1', () => {
      const p = s.address().port;
      s.close(() => resolve(p));
    });
    s.on('error', reject);
  });
}

(async () => {
  // 1. Manifest & asset integrity
  const manifest = JSON.parse(fs.readFileSync(path.join(EXT_DIR, 'manifest.json'), 'utf8'));
  const expectedFiles = [
    manifest.background.service_worker,
    manifest.action.default_popup,
    manifest.icons['128'],
    ...manifest.content_scripts.flatMap(cs => [...(cs.js || []), ...(cs.css || [])]),
  ];
  ok(
    'manifest.json valid MV3 and all referenced extension files exist',
    manifest.manifest_version === 3 && expectedFiles.every(f => fs.existsSync(path.join(EXT_DIR, f))),
    JSON.stringify(expectedFiles)
  );

  // 2. Import parser: Rebound bundle, raw URL, mcpServers JSON
  const bundle = JSON.stringify({
    reboundAiStudio: 1,
    projects: [
      { name: 'alpha', url: `${LOOPBACK}:9101/mcp/tok1`, folder: 'C:/dev/alpha', port: 9101 },
      { name: 'beta', url: `${LOOPBACK}:9102/mcp/tok2`, folder: 'C:/dev/beta', port: 9102 },
    ],
  });
  const impBundle = P.parseReboundImport(bundle);
  const impRaw = P.parseReboundImport(`Link: ${LOOPBACK}:9103/mcp/tok3\nhttps://box.tail.example/demo/mcp/tok4`);
  const impClaude = P.parseReboundImport(JSON.stringify({ mcpServers: { myproj: { url: `${LOOPBACK}:9104/mcp/tok5` } } }));
  ok(
    'parseReboundImport handles AI Studio bundle, raw URLs, and mcpServers JSON',
    impBundle.length === 2 &&
      impBundle[0].name === 'alpha' &&
      impRaw.length === 2 &&
      impRaw[1].name === 'demo' &&
      impClaude.length === 1 &&
      impClaude[0].name === 'myproj',
    JSON.stringify({ impBundle, impRaw, impClaude })
  );

  // 2b. Tool images travel to the page as { mimeType, data } (never inside the text reply)
  const imgs = P.extractMcpImages({ content: [
    { type: 'text', text: 'Image: a.png' },
    { type: 'image', mimeType: 'image/png', data: 'iVBOR' },
    { type: 'image', data: 'R0lG' },
    { type: 'image', mimeType: 'image/png', data: '' },
  ] });
  ok(
    'extractMcpImages keeps non-empty image blocks with their type',
    imgs.length === 2 && imgs[0].data === 'iVBOR' && imgs[1].mimeType === 'image/png' &&
      P.extractMcpImages({ content: 'x' }).length === 0 && P.extractMcpImages(null).length === 0,
    JSON.stringify(imgs)
  );

  // 2c. Full multimodal media extraction (image, audio, video, PDF)
  const multiMedia = P.extractMcpMedia({ content: [
    { type: 'text', text: 'Attached media' },
    { type: 'image', mimeType: 'image/png', data: 'iVBOR' },
    { type: 'audio', mimeType: 'audio/mpeg', data: 'SUQz' },
    { type: 'resource', resource: { uri: 'rebound-media://demo.mp4', mimeType: 'video/mp4', blob: 'AAAA' } },
    { type: 'resource', resource: { uri: 'rebound-media://spec.pdf', mimeType: 'application/pdf', blob: 'JVBER' } },
  ] });
  ok(
    'extractMcpMedia extracts image, audio, video, and PDF multimodal blocks',
    multiMedia.length === 4 &&
      multiMedia[0].kind === 'image' &&
      multiMedia[1].kind === 'audio' &&
      multiMedia[2].kind === 'video' &&
      multiMedia[2].filename === 'demo.mp4' &&
      multiMedia[3].kind === 'pdf',
    JSON.stringify(multiMedia)
  );

  // 3. System instructions builder, exact config matching, profile naming & idempotent merge
  const profSingle = P.buildInstructionProfileName([impBundle[0]]);
  const profMulti = P.buildInstructionProfileName(impBundle);
  const profMultiReversed = P.buildInstructionProfileName([impBundle[1], impBundle[0]]);
  const profDisabled = P.buildInstructionProfileName([{ name: 'off', enabled: false }]);
  ok(
    'buildInstructionProfileName formats single/multi enabled project names canonically',
    profSingle === 'Rebound · alpha' &&
      profMulti === 'Rebound · alpha + beta' &&
      profMultiReversed === 'Rebound · alpha + beta' &&
      profDisabled === '',
    JSON.stringify({ profSingle, profMulti, profMultiReversed, profDisabled })
  );

  const cfgA = P.buildInstructionConfig({ projects: [impBundle[0]] });
  const cfgAB = P.buildInstructionConfig({ projects: impBundle });
  const cfgBA = P.buildInstructionConfig({ projects: [impBundle[1], impBundle[0]] });
  const cfgOtherFolder = P.buildInstructionConfig({ projects: [Object.assign({}, impBundle[0], { folder: 'D:/other/alpha' })] });
  ok(
    'buildInstructionConfig produces identical key regardless of order and distinct keys for different configs',
    cfgAB.key === cfgBA.key &&
      cfgA.key !== cfgAB.key &&
      cfgA.key !== cfgOtherFolder.key,
    JSON.stringify({ cfgA, cfgAB, cfgBA, cfgOtherFolder })
  );

  const fakeTools = [
    {
      name: 'read_file',
      description: 'Read a UTF-8 file',
      inputSchema: {
        type: 'object',
        properties: { path: { type: 'string' }, offset: { type: 'number' } },
        required: ['path'],
      },
    },
    {
      name: 'edit_file',
      description: 'Replace exact snippets',
      inputSchema: {
        type: 'object',
        properties: { path: { type: 'string' }, old_text: { type: 'string' }, new_text: { type: 'string' } },
        required: ['path'],
      },
    },
  ];
  const prompt = P.buildSystemInstructions({
    projects: [impBundle[0]],
    toolsByProject: { [impBundle[0].id]: fakeTools },
    instructionsByProject: { [impBundle[0].id]: 'Read AGENTS.md first.' },
  });
  const meta = P.parseInstructionMeta(prompt);
  const matchExact = P.doesInstructionMatchConfig(prompt, 'Rebound · alpha', cfgA);
  const matchDiffCfg = P.doesInstructionMatchConfig(prompt, 'Rebound · alpha', cfgAB);
  const matchDiffFolder = P.doesInstructionMatchConfig(prompt, 'Rebound · alpha', cfgOtherFolder);
  const matchUserOwn = P.doesInstructionMatchConfig('My personal translator instructions.', 'Translator', cfgA);
  ok(
    'parseInstructionMeta & doesInstructionMatchConfig match exact config and protect other configs/user prompts',
    meta.hasReboundBlock === true &&
      meta.key === cfgA.key &&
      matchExact.matches === true &&
      matchDiffCfg.matches === false &&
      matchDiffFolder.matches === false &&
      matchUserOwn.matches === false,
    JSON.stringify({ meta, matchExact, matchDiffCfg, matchDiffFolder, matchUserOwn })
  );
  const bgSrc = fs.readFileSync(path.join(ROOT, 'extensions/aistudio-bridge/background.js'), 'utf8');
  const ctSrc = fs.readFileSync(path.join(ROOT, 'extensions/aistudio-bridge/content.js'), 'utf8');
  ok(
    'autoInject defaults to false in both background.js and content.js',
    /autoInject:\s*false/.test(bgSrc) && /autoInject:\s*false/.test(ctSrc) && !/autoInject:\s*true/.test(bgSrc) && !/autoInject:\s*true/.test(ctSrc),
    'autoInject default check'
  );
  const merged1 = P.mergeSystemInstructions('Always reply concisely.', prompt);
  const merged2 = P.mergeSystemInstructions(merged1, prompt.replace('Read AGENTS.md first.', 'Updated rule.'));
  ok(
    'buildSystemInstructions & mergeSystemInstructions preserve user text, include explicit project routing, and replace cleanly on re-inject',
    merged1.startsWith('Always reply concisely.') &&
      merged1.includes('read_file(path*:string, offset:number)') &&
      merged1.includes('"project":"alpha"') &&
      merged2.includes('Updated rule.') &&
      !merged2.includes('Read AGENTS.md first.') &&
      merged2.split(P.MARKER_START).length === 2,
    merged2.slice(0, 240)
  );

  // 3a. Run button safety filter & new_chat -> saved prompt transition
  ok(
    'isDisallowedRunButtonMeta blocks Rerun/Regenerate/Settings/Stop and allows composer Run; new_chat transition preserved',
    P.isDisallowedRunButtonMeta('Rerun this turn') === true &&
      P.isDisallowedRunButtonMeta('Regenerate response') === true &&
      P.isDisallowedRunButtonMeta('Run settings') === true &&
      P.isDisallowedRunButtonMeta('Stop generating') === true &&
      P.isDisallowedRunButtonMeta('Arr\u00eater') === true &&
      P.isDisallowedRunButtonMeta('Run') === false &&
      P.isDisallowedRunButtonMeta('Run (Ctrl+Enter)') === false &&
      P.isDisallowedRunButtonMeta('Ex\u00e9cuter') === false &&
      !/aria-label\*="Run"/i.test(ctSrc) &&
      P.isNewAiStudioChatSaveTransition('https://aistudio.google.com/prompts/new_chat', 'https://aistudio.google.com/prompts/1a2b3c') === true &&
      P.isNewAiStudioChatSaveTransition('https://aistudio.google.com/prompts/1a2b3c', 'https://aistudio.google.com/prompts/4d5e6f') === false &&
      P.isNewAiStudioChatSaveTransition('https://aistudio.google.com/prompts/1a2b3c', 'https://aistudio.google.com/prompts/new_chat') === false,
    'run button & new_chat save transition guard'
  );

  // 3b. Preset project subset selection & explicit Create vs Update planning
  const subOnlyBeta = P.filterSelectedProjects(impBundle, [impBundle[1].id]);
  const cfgSubBeta = P.buildInstructionConfig({ projects: subOnlyBeta });
  const planClosed = P.planInstructionAction({ panelOpen: false }, cfgSubBeta);
  const planMatchCur = P.planInstructionAction(
    { panelOpen: true, hasProfileUi: true, currentName: 'Rebound · alpha', currentText: prompt },
    cfgA
  );
  const planMatchSaved = P.planInstructionAction(
    { panelOpen: true, hasProfileUi: true, currentName: 'Other', currentText: 'Other text', visibleSavedNames: ['Other', 'Rebound · beta'] },
    cfgSubBeta
  );
  const planCreateAlongside = P.planInstructionAction(
    { panelOpen: true, hasProfileUi: true, currentName: 'Translator', currentText: 'My translator', visibleSavedNames: ['Translator'] },
    cfgSubBeta
  );
  const planForceNew = P.planInstructionAction(
    { panelOpen: true, hasProfileUi: true, currentName: 'Rebound · alpha', currentText: prompt },
    cfgA,
    { forceNew: true }
  );
  ok(
    'filterSelectedProjects & planInstructionAction clearly distinguish create vs update and preserve existing presets',
    subOnlyBeta.length === 1 &&
      subOnlyBeta[0].name === 'beta' &&
      planClosed.action === 'match_or_create' &&
      planMatchCur.action === 'update' &&
      planMatchSaved.action === 'update' &&
      planMatchSaved.matchedSavedName === 'Rebound · beta' &&
      planCreateAlongside.action === 'create' &&
      planCreateAlongside.preservesCurrent === true &&
      planForceNew.action === 'create',
    JSON.stringify({ subOnlyBeta, planClosed, planMatchCur, planMatchSaved, planCreateAlongside, planForceNew })
  );

  // 3c. Gemini Web Auto-Continuation engine (state detection, stagnation guard, bounded retry, prompt builder)
  const gemAdapter = AC.getAdapterForHost('gemini.google.com');
  const otherAdapter = AC.getAdapterForHost('example.com');
  const stGen = AC.classifyTurnState({ isGenerating: true, lastTurnText: 'partial...' }, {});
  const stBtn = AC.classifyTurnState({ isGenerating: false, hasContinueButton: true, lastTurnText: 'Step 1 done.' }, {});
  const stCue = AC.classifyTurnState(
    { isGenerating: false, lastTurnText: 'Etape 1 terminee. Limite d\'appels d\'outils atteinte. Envoie \u00ab continue \u00bb pour poursuivre.' },
    { consecutiveCount: 0, maxConsecutive: 8 }
  );
  const stChecklist = AC.classifyTurnState(
    { isGenerating: false, lastTurnText: 'Progress:\n- [x] Step 1\n- [ ] Step 2 remaining' },
    { consecutiveCount: 1, maxConsecutive: 8 }
  );
  const stFence = AC.classifyTurnState(
    { isGenerating: false, lastTurnText: 'Here is the file:\n```js\nfunction demo() {' },
    { consecutiveCount: 0, maxConsecutive: 8 }
  );
  const stDone = AC.classifyTurnState(
    { isGenerating: false, lastTurnText: 'Tout est termin\u00e9, les tests passent et le commit est pouss\u00e9.' },
    { consecutiveCount: 2, maxConsecutive: 8 }
  );
  const stStag = AC.classifyTurnState(
    { isGenerating: false, lastTurnText: 'Envoie \u00ab continue \u00bb pour poursuivre l\'etape 2 du plan de migration complet.' },
    { previousTexts: ['Envoie \u00ab continue \u00bb pour poursuivre l\'etape 2 du plan de migration complet.'], consecutiveCount: 2, maxConsecutive: 8 }
  );
  const stErrRetry = AC.classifyTurnState(
    { isGenerating: false, hasRetryButton: true, errorText: 'Something went wrong' },
    { consecutiveRetries: 0, maxRetries: 2 }
  );
  const stErrCap = AC.classifyTurnState(
    { isGenerating: false, hasRetryButton: true, errorText: 'Something went wrong' },
    { consecutiveRetries: 2, maxRetries: 2 }
  );
  const stMaxCap = AC.classifyTurnState(
    { isGenerating: false, hasContinueButton: true, lastTurnText: 'More...' },
    { consecutiveCount: 8, maxConsecutive: 8 }
  );
  const frPrompt = AC.buildContinuationPrompt({ lastTurnText: 'Etape 1 terminee, envoie continue.' }, {}, 2);
  const enPrompt = AC.buildContinuationPrompt({ lastTurnText: 'Step 1 finished, reply continue.' }, {}, 2);
  const stConfirm = AC.classifyTurnState(
    { isGenerating: false, hasConfirmButton: true, lastTurnText: 'Plan pr\u00eat.' },
    { consecutiveCount: 0, maxConsecutive: 8 }
  );
  const stConfirmDone = AC.classifyTurnState(
    { isGenerating: false, hasConfirmButton: true, lastTurnText: 'Tout est termin\u00e9, la release est publi\u00e9e.' },
    { consecutiveCount: 1, maxConsecutive: 8 }
  );
  const stFrAsk = AC.classifyTurnState(
    { isGenerating: false, lastTurnText: 'Plan pr\u00eat. Tu veux que j\u2019applique le correctif complet et publie la v3.20.2 maintenant ?' },
    { consecutiveCount: 0, maxConsecutive: 8 }
  );
  const stEnAsk = AC.classifyTurnState(
    { isGenerating: false, lastTurnText: 'Patch is ready. Want me to apply the fix and run the tests now?' },
    { consecutiveCount: 0, maxConsecutive: 8 }
  );
  const stFrShort = AC.classifyTurnState(
    { isGenerating: false, lastTurnText: '\u00c9tape 1 termin\u00e9e. On continue ?' },
    { consecutiveCount: 0, maxConsecutive: 8 }
  );
  const stFrVasy = AC.classifyTurnState(
    { isGenerating: false, lastTurnText: 'R\u00e9ponds simplement \u00ab vas-y \u00bb pour que je lance la suite.' },
    { consecutiveCount: 0, maxConsecutive: 8 }
  );
  const mergedDraft = AC.mergePromptWithComposerDraft(frPrompt, 'Ajoute aussi un test pour Brave.', '');
  const mergedEmpty = AC.mergePromptWithComposerDraft(frPrompt, '   ', '');
  const mergedStale = AC.mergePromptWithComposerDraft(frPrompt, frPrompt, frPrompt);
  const mergedStalePrev = AC.mergePromptWithComposerDraft(enPrompt, AC.buildContinuationPrompt({ lastTurnText: 'Etape 1 terminee, je continue la suite.' }, {}, 1), '');
  const frDevPrompt = AC.buildContinuationPrompt({ lastTurnText: '\u00c9tape 1 termin\u00e9e.' }, { promptPreset: 'dev' }, 2);
  const enDevPrompt = AC.buildContinuationPrompt({ lastTurnText: 'Step 1 done.' }, { promptPreset: 'dev' }, 2);
  const stFrRemaining = AC.classifyTurnState(
    {
      isGenerating: false,
      lastTurnText:
        'Restant \u00e0 ex\u00e9cuter (prochaine relance)\n1. Sauvegarder les captures\n2. Ex\u00e9cuter le script de traitement\n' +
        'x'.repeat(1600) +
        '\n3. Lancer les tests finaux.',
    },
    { consecutiveCount: 0, maxConsecutive: 8 }
  );
  const stEnRemaining = AC.classifyTurnState(
    { isGenerating: false, lastTurnText: 'Remaining to execute:\n1. Run unit tests\n2. Push release' },
    { consecutiveCount: 0, maxConsecutive: 8 }
  );
  const stEnShort = AC.classifyTurnState(
    { isGenerating: false, lastTurnText: 'Step 1 done. Shall we continue?' },
    { consecutiveCount: 0, maxConsecutive: 8 }
  );
  const stOpenChoice = AC.classifyTurnState(
    { isGenerating: false, lastTurnText: '1. Option A\n2. Option B\nSur lequel veux-tu encha\u00eener ?' },
    { consecutiveCount: 0, maxConsecutive: 8 }
  );
  const stNextContinueShot = AC.classifyTurnState(
    {
      isGenerating: false,
      lastTurnText:
        'Au prochain continue : terminer l\'upload des 4 fichiers dans jeux-mobiles-h3/ sur Drive via gdrive.exe, ouvrir le notebook dans Colab Pro sur A100 et lancer les 8 clips restants.',
    },
    { consecutiveCount: 0, maxConsecutive: 8, continueMode: 'cues_only' }
  );
  const stGenericUntilDone = AC.classifyTurnState(
    { isGenerating: false, lastTurnText: 'Upload des 2 premiers fichiers effectu\u00e9 sur Drive.' },
    { consecutiveCount: 0, maxConsecutive: 8 }
  );
  const stGenericCuesOnly = AC.classifyTurnState(
    { isGenerating: false, lastTurnText: 'Upload des 2 premiers fichiers effectu\u00e9 sur Drive.' },
    { consecutiveCount: 0, maxConsecutive: 8, continueMode: 'cues_only' }
  );
  const stZeroRemaining = AC.classifyTurnState(
    { isGenerating: false, lastTurnText: '0 clips restants, tout est termin\u00e9.' },
    { consecutiveCount: 1, maxConsecutive: 8 }
  );
  const stQuotedTagsIgnored = AC.classifyTurnState(
    {
      isGenerating: false,
      lastTurnText: 'Note: when finished, end with `[REBOUND_DONE]` or `[REBOUND_ASK]`. Step 1 done, proceeding to step 2.',
    },
    { consecutiveCount: 0, maxConsecutive: 8 }
  );
  const stExplicitAskTag = AC.classifyTurnState(
    {
      isGenerating: false,
      lastTurnText: 'Which environment should I target?\n[REBOUND_ASK]',
    },
    { consecutiveCount: 1, maxConsecutive: 8 }
  );
  const stMcpBusy = AC.classifyTurnState(
    {
      isGenerating: false,
      lastTurnText: 'Started background render.',
      groundTruth: { connectedServers: 1, runningJobs: 1, activeCalls: 0, pendingAccessCount: 0, hasPlan: false },
    },
    { consecutiveCount: 0, maxConsecutive: 8 }
  );
  const stMcpAccessPending = AC.classifyTurnState(
    {
      isGenerating: false,
      lastTurnText: 'Requesting folder access.',
      groundTruth: {
        connectedServers: 1,
        runningJobs: 0,
        activeCalls: 0,
        pendingAccessCount: 1,
        pendingAccessSummary: 'folder: D:/extra',
        hasPlan: true,
        totalSteps: 3,
        doneSteps: 1,
        remainingSteps: 2,
      },
    },
    { consecutiveCount: 0, maxConsecutive: 8 }
  );
  const gtPlanRemaining = {
    connectedServers: 1,
    runningJobs: 0,
    activeCalls: 0,
    pendingAccessCount: 0,
    hasPlan: true,
    totalSteps: 4,
    doneSteps: 2,
    remainingSteps: 2,
    blockedSteps: 0,
    nextStepTitle: 'Upload remaining 4 files',
  };
  const stMcpPlanRemaining = AC.classifyTurnState(
    { isGenerating: false, lastTurnText: 'Uploaded batch 1.', groundTruth: gtPlanRemaining },
    { consecutiveCount: 0, maxConsecutive: 8, continueMode: 'cues_only' }
  );
  const planStepPrompt = AC.buildContinuationPrompt(
    { lastTurnText: 'Etape 1 terminee.', groundTruth: gtPlanRemaining },
    {},
    2
  );
  const stMcpPlanComplete = AC.classifyTurnState(
    {
      isGenerating: false,
      lastTurnText: 'All files uploaded and verified.',
      groundTruth: { connectedServers: 1, runningJobs: 0, activeCalls: 0, pendingAccessCount: 0, hasPlan: true, totalSteps: 4, doneSteps: 4, remainingSteps: 0, blockedSteps: 0 },
    },
    { consecutiveCount: 2, maxConsecutive: 8 }
  );
  const stMcpPlanBlocked = AC.classifyTurnState(
    {
      isGenerating: false,
      lastTurnText: 'Waiting for credentials.',
      groundTruth: { connectedServers: 1, runningJobs: 0, activeCalls: 0, pendingAccessCount: 0, hasPlan: true, totalSteps: 4, doneSteps: 2, remainingSteps: 2, blockedSteps: 2 },
    },
    { consecutiveCount: 2, maxConsecutive: 8 }
  );
  const pillOff = AC.formatPillSummary({ enabled: false, maxConsecutive: 8 });
  const pillIdle = AC.formatPillSummary({ enabled: true, status: 'done', statusReason: 'Turn complete (no continue cue / button)', consecutiveCount: 0, maxConsecutive: 8 });
  const pillAsk = AC.formatPillSummary({ enabled: true, status: 'done', statusReason: 'Waiting for your answer / choice', consecutiveCount: 0, maxConsecutive: 8 });
  const pillMcpAsk = AC.formatPillSummary({ enabled: true, status: 'done', statusReason: 'MCP approval needed: folder: D:/extra', consecutiveCount: 0, maxConsecutive: 8 });
  const pillDone = AC.formatPillSummary({ enabled: true, status: 'done', statusReason: 'Task marked complete', consecutiveCount: 2, maxConsecutive: 8 });
  const pillPlanDone = AC.formatPillSummary({ enabled: true, status: 'done', statusReason: 'All plan steps completed', consecutiveCount: 3, maxConsecutive: 8 });
  const pillBusy = AC.formatPillSummary({ enabled: true, status: 'mcp_busy', statusReason: 'mcp_jobs_running (1)', consecutiveCount: 1, maxConsecutive: 8 });
  const pillLive = AC.formatPillSummary({ enabled: true, status: 'generating', consecutiveCount: 1, maxConsecutive: 8 });
  const pillAllow = AC.formatPillSummary({ enabled: true, status: 'allowing', consecutiveCount: 0, maxConsecutive: 8 });
  const stAllowMidTurn = AC.classifyTurnState(
    { isGenerating: true, hasAllowButton: true, lastTurnText: '' },
    { consecutiveCount: 0, maxConsecutive: 8, autoAllow: true, allowCount: 0, maxAutoAllows: 40 }
  );
  const stAllowOff = AC.classifyTurnState(
    { isGenerating: true, hasAllowButton: true, lastTurnText: '' },
    { consecutiveCount: 0, maxConsecutive: 8, autoAllow: false, allowCount: 0, maxAutoAllows: 40 }
  );
  const stAllowCap = AC.classifyTurnState(
    { isGenerating: true, hasAllowButton: true, lastTurnText: '' },
    { consecutiveCount: 0, maxConsecutive: 8, autoAllow: true, allowCount: 40, maxAutoAllows: 40 }
  );
  ok(
    'ReboundAutoContinue detects generating/allow/continue/confirm/error/done/stagnation/limits, quick ON/STOP pill & new-chat transition accurately',
    AC.DEFAULT_CONFIG.enabled === false &&
      AC.DEFAULT_CONFIG.autoAllow === true &&
      Boolean(AC.AUTOCONTINUE_VERSION) &&
      Boolean(gemAdapter) &&
      gemAdapter.id === 'gemini' &&
      otherAdapter === null &&
      stGen.state === 'generating' &&
      stAllowMidTurn.state === 'needs_allow_button' &&
      stAllowMidTurn.action === 'click_allow' &&
      stAllowOff.state === 'generating' &&
      stAllowCap.state === 'allow_limit' &&
      stAllowCap.action === 'stop' &&
      stBtn.action === 'click_continue' &&
      stConfirm.action === 'click_confirm' &&
      stConfirmDone.action === 'stop' &&
      stCue.action === 'send_prompt' &&
      stFrAsk.action === 'send_prompt' &&
      stEnAsk.action === 'send_prompt' &&
      stFrShort.action === 'send_prompt' &&
      stFrVasy.action === 'send_prompt' &&
      mergedDraft.mergedDraft === true &&
      mergedDraft.text.startsWith(frPrompt) &&
      mergedDraft.text.endsWith('Ajoute aussi un test pour Brave.') &&
      mergedEmpty.mergedDraft === false &&
      mergedEmpty.text === frPrompt &&
      mergedStale.mergedDraft === false &&
      mergedStale.text === frPrompt &&
      mergedStalePrev.mergedDraft === false &&
      mergedStalePrev.text === enPrompt &&
      stFrRemaining.action === 'send_prompt' &&
      stEnRemaining.action === 'send_prompt' &&
      stEnShort.action === 'send_prompt' &&
      stOpenChoice.state === 'done' &&
      stOpenChoice.reason === 'needs_user_input' &&
      stNextContinueShot.action === 'send_prompt' &&
      stNextContinueShot.reason === 'explicit_continue_cue' &&
      stGenericUntilDone.action === 'send_prompt' &&
      stGenericUntilDone.reason === 'until_done_active' &&
      stGenericCuesOnly.state === 'done' &&
      stZeroRemaining.state === 'done' &&
      stQuotedTagsIgnored.action === 'send_prompt' &&
      stExplicitAskTag.state === 'done' &&
      stExplicitAskTag.reason === 'needs_user_input' &&
      stMcpBusy.state === 'mcp_busy' &&
      stMcpBusy.action === 'wait' &&
      stMcpAccessPending.state === 'done' &&
      stMcpAccessPending.reason === 'mcp_access_pending' &&
      stMcpPlanRemaining.action === 'send_prompt' &&
      stMcpPlanRemaining.reason === 'mcp_plan_remaining' &&
      planStepPrompt.includes('Upload remaining 4 files') &&
      planStepPrompt.includes('[REBOUND_DONE]') &&
      stMcpPlanComplete.state === 'done' &&
      stMcpPlanComplete.reason === 'mcp_plan_complete' &&
      stMcpPlanBlocked.state === 'done' &&
      stMcpPlanBlocked.reason === 'mcp_plan_blocked' &&
      stChecklist.action === 'send_prompt' &&
      stFence.action === 'send_prompt' &&
      stDone.state === 'done' &&
      stStag.state === 'stagnated' &&
      stErrRetry.action === 'click_retry' &&
      stErrCap.action === 'stop' &&
      stMaxCap.state === 'limit_reached' &&
      pillOff.quickAction === 'ON' &&
      pillIdle.quickAction === 'STOP' &&
      pillIdle.shortState === 'Idle' &&
      pillAsk.shortState === 'Ask' &&
      pillMcpAsk.shortState === 'Ask' &&
      pillDone.shortState === 'Done' &&
      pillPlanDone.shortState === 'Done' &&
      pillBusy.shortState === 'Busy' &&
      pillLive.shortState === 'Live' &&
      pillAllow.shortState === 'Allow' &&
      AC.isConfirmButtonLabel('Yes, Please', false) === true &&
      AC.isConfirmButtonLabel("Oui, s'il vous pla\u00eet", false) === true &&
      AC.isConfirmButtonLabel('Yes', false) === false &&
      AC.isConfirmButtonLabel('Yes', true) === true &&
      AC.isConfirmButtonLabel('No', true) === false &&
      AC.isAllowButtonLabel('Allow once', false) === 5 &&
      AC.isAllowButtonLabel('Autoriser une fois', false) === 5 &&
      AC.isAllowButtonLabel('Allow for this chat', false) === 4 &&
      AC.isAllowButtonLabel('Autoriser pour cette discussion', false) === 4 &&
      AC.isAllowButtonLabel('Allow', false) === 0 &&
      AC.isAllowButtonLabel('Allow', true) === 3 &&
      AC.isAllowButtonLabel('Autoriser', true) === 3 &&
      AC.isAllowButtonLabel('Approuver', true) === 3 &&
      AC.isAllowButtonLabel('Always allow', false) === 0 &&
      AC.isAllowButtonLabel('Always allow', true) === 2 &&
      AC.isAllowButtonLabel('Toujours autoriser', true) === 2 &&
      AC.isAllowButtonLabel('Always allow for this tool', true) === 2 &&
      AC.isAllowButtonLabel('Confirm', false) === 0 &&
      AC.isAllowButtonLabel('Confirm', true) === 1 &&
      AC.isAllowButtonLabel('Accepter', false) === 0 &&
      AC.isAllowButtonLabel('Accepter', true) === 1 &&
      AC.isAllowButtonLabel("Don't allow", true) === 0 &&
      AC.isAllowButtonLabel('Ne pas autoriser', true) === 0 &&
      AC.isAllowButtonLabel('Deny', true) === 0 &&
      AC.isAllowButtonLabel('Refuser', true) === 0 &&
      AC.isNonToolPermissionContext('Accept cookies to continue using Google services') === true &&
      AC.isNonToolPermissionContext('Supprimer cette discussion d\u00e9finitivement ?') === true &&
      AC.isNonToolPermissionContext('Allow camera and microphone access') === true &&
      AC.isNonToolPermissionContext('Sign in with OAuth to access your Google Drive and Gmail') === true &&
      AC.isNonToolPermissionContext('Activer votre activit\u00e9 dans les applications Gemini ?') === true &&
      AC.isNonToolPermissionContext('Autoriser Rebound MCP \u00e0 ex\u00e9cuter write_file ?') === false &&
      AC.isNewChatUrlTransition('https://gemini.google.com/app', 'https://gemini.google.com/app/abc123') === true &&
      AC.isNewChatUrlTransition('https://gemini.google.com/app/abc123', 'https://gemini.google.com/app/def456') === false &&
      frPrompt.includes('relance auto #2') &&
      !frPrompt.includes('commit') &&
      enPrompt.includes('auto-continue #2') &&
      !enPrompt.includes('commit') &&
      frDevPrompt.includes('commit/livraison') &&
      enDevPrompt.includes('commit/release'),
    JSON.stringify({ stGen, stAllowMidTurn, stAllowOff, stAllowCap, stBtn, stConfirm, stConfirmDone, stCue, stFrAsk, stEnAsk, stFrShort, stEnShort, stOpenChoice, stChecklist, stFence, stDone, stStag, stErrRetry, stErrCap, stMaxCap, pillOff, pillIdle, pillDone, pillLive, pillAllow })
  );

  // 3d. AI Studio Power Suite (5 Profiles + aliases, Output Length & Temp, Dynamic Thinking, Telemetry, Context Health, Compaction/Handoff, Native FC, Build/Live, Swarm)
  const profArch = PWR.getAgentProfile('architect');
  const profDeep = PWR.getAgentProfile('deep_code');
  const profFast = PWR.getAgentProfile('fast_exec');
  const profDebug = PWR.getAgentProfile('debug_audit');
  const profAnalystAlias = PWR.getAgentProfile('analyst');
  const allProfs = PWR.listAgentProfiles();
  const thinkErr = PWR.suggestThinkingLevel({ currentLevel: 'low', hadToolError: true });
  const thinkSubErr = PWR.suggestThinkingLevel({ currentLevel: 'low', hadSubError: true });
  const thinkMaxTok = PWR.suggestThinkingLevel({ currentLevel: 'high', finishReason: 'MAX_TOKENS' });
  const thinkSmooth = PWR.suggestThinkingLevel({ currentLevel: 'high', consecutiveSmoothTurns: 4 });
  const clampMax = PWR.clampSettingValue('max', 1, 65536, 65536);
  const clamp8k = PWR.clampSettingValue(65536, 1, 8192, 65536);
  const telJson = PWR.parseUsageTelemetry({
    usageMetadata: { promptTokenCount: 15000, candidatesTokenCount: 1200, thoughtsTokenCount: 2800, totalTokenCount: 19000 },
    candidates: [{ finishReason: 'STOP' }],
    modelVersion: 'gemini-2.5-pro',
  });
  const telStream = PWR.parseUsageTelemetry('data: {"usageMetadata":{"totalTokenCount":42000},"candidates":[{"finishReason":"MAX_TOKENS"}]}');
  const domCnt = PWR.parseDomTokenCounter('650,000 / 1,048,576 tokens');
  const healthWarn = PWR.evaluateContextHealth(650000, 1048576);
  const healthCrit = PWR.evaluateContextHealth(900000, 1048576);
  const compacted = PWR.compactOldToolResultsText('<rebound_results><result tool="read_file" status="ok">Line 1\n' + 'X'.repeat(500) + '</result></rebound_results>');
  const handoff = PWR.buildHandoffPrompt({ projects: [impBundle[0]], activityLog: [{ ok: true, label: 'edit_file' }], telemetry: telJson });
  const nativeCall = PWR.parseNativeFunctionCallBlock('{"project":"alpha","path":"README.md"}', 'read_file');
  const nativeEmptyProj = PWR.parseNativeFunctionCallBlock('{"project":"","path":"README.md"}', 'read_file');
  const nativeBadJson = PWR.parseNativeFunctionCallBlock('{"path": "README.md", broken', 'read_file');
  const buildFiles = PWR.extractBuildExportFiles('```tsx\n// file: src/App.tsx\nexport default function App() {}\n```\n```js\n// file: ../escape.js\nbad\n```');
  const surfBuild = PWR.detectAiStudioSurface('https://aistudio.google.com/apps/demo');
  const surfLive = PWR.detectAiStudioSurface('https://aistudio.google.com/live');
  const surfCmp = PWR.detectAiStudioSurface('https://aistudio.google.com/prompts/new_chat?compare=true');
  const liveTrig = PWR.parseLiveVoiceTrigger('Rebound: run tests now');
  const multiDecls = P.buildGeminiFunctionDeclarationsForProjects(impBundle, {
    [impBundle[0].id]: fakeTools,
    [impBundle[1].id]: fakeTools,
  });
  const swarmPrompt = PWR.buildSwarmWorkerPrompt({ role: 'Worker-1', project: 'alpha', branch: 'rebound-swarm-w1', task: 'Add tests' }, 'Ship v3.20');
  const comparePrompt = PWR.buildCompareReviewPrompt([{ role: 'Worker-1', project: 'alpha', branch: 'rebound-swarm-w1', task: 'Add tests' }], 'Ship v3.20');
  ok(
    'ReboundAiStudioPower covers 6 profiles (incl. image_gen, output/temp/model + analyst alias), isolated dynamic thinking + MAX_TOKENS boost, telemetry, compaction/handoff, native FC, Build/Live & Swarm',
    allProfs.length === 6 &&
      profArch && profArch.googleSearch === true && profArch.maxOutputTokens === 65536 && profArch.temperature === 0.4 &&
      profDeep && profDeep.thinking === 'high' && profDeep.maxOutputTokens === 65536 && profDeep.googleSearch === false && profDeep.temperature === 0.15 &&
      profFast && profFast.thinking === 'low' && profFast.maxOutputTokens === 65536 &&
      profDebug && profDebug.codeExecution === true && profAnalystAlias && profAnalystAlias.id === 'debug_audit' &&
      thinkErr.level === 'high' && thinkSubErr.level === 'high' && thinkSubErr.reason === 'batch_sub_error_recovery' &&
      thinkMaxTok.level === 'medium' && thinkMaxTok.boostMaxOutput === true &&
      thinkSmooth.level === 'low' &&
      clampMax.value === 65536 && clamp8k.value === 8192 && clamp8k.clamped === true &&
      telJson && telJson.totalTokens === 19000 && telJson.finishReason === 'STOP' &&
      telStream && telStream.totalTokens === 42000 && telStream.finishReason === 'MAX_TOKENS' &&
      domCnt && domCnt.totalTokens === 650000 &&
      healthWarn.level === 'warn' && healthCrit.level === 'critical' &&
      compacted.includes('compacted="true"') && compacted.length < 250 &&
      handoff.includes('Rebound Handoff') &&
      nativeCall && nativeCall.tool === 'read_file' && nativeCall.project === 'alpha' && nativeCall.arguments.path === 'README.md' &&
      nativeEmptyProj && nativeEmptyProj.valid === true && !Object.prototype.hasOwnProperty.call(nativeEmptyProj.arguments, 'project') &&
      nativeBadJson && nativeBadJson.valid === false && /Malformed/i.test(nativeBadJson.error || '') &&
      manifest.content_scripts.some(cs => cs.world === 'MAIN' && (cs.js || []).includes('telemetry-main.js')) &&
      buildFiles.length === 1 && buildFiles[0].path === 'src/App.tsx' &&
      surfBuild === 'build' && surfLive === 'live' && surfCmp === 'compare' &&
      liveTrig && liveTrig.command === 'run tests now' &&
      multiDecls.length === 2 + P.AISTUDIO_META_TOOLS.length && multiDecls[0].parameters.properties.project.enum.length === 2 &&
      swarmPrompt.includes('rebound-swarm-w1') && comparePrompt.includes('merge verdict'),
    JSON.stringify({ thinkErr, thinkSubErr, thinkMaxTok, thinkSmooth, clampMax, clamp8k, telJson, telStream, domCnt, healthWarn, healthCrit, nativeCall, buildFiles })
  );

  // 4. Tool call extraction: multi-call, fenced JSON, trailing comma, raw control chars, stray lang label, ignores results & templates, surfaces parse errors
  const sampleModelReply = [
    'Let me inspect the repo.',
    '<rebound_results><result tool="read_file" status="ok"><rebound_call>{"tool":"delete_path","arguments":{"path":"ignore.txt"}}</rebound_call></result></rebound_results>',
    '<rebound_call>',
    '```json',
    '{"tool": "read_file", "arguments": {"path": "README.md",}}',
    '```',
    '</rebound_call>',
    '<rebound_call>code JSON{"project": "alpha", "tool": "edit_file", "arguments": {"path": "a.js", "old_text": "/a\\s+b/", "new_text": "line1\nline2"}}</rebound_call>',
    '<rebound_call>{"tool":"<tool_name>","arguments":{}}</rebound_call>',
    '<rebound_call>[{"tool":"list_directory","arguments":{}},{"tool":"git_status","arguments":{}}]</rebound_call>',
    '<rebound_call>{bad json</rebound_call>',
  ].join('\n');
  const extracted = P.extractToolCalls(sampleModelReply);
  ok(
    'extractToolCalls parses valid/fenced/trailing-comma/raw-newline/array calls, ignores results & placeholders, reports malformed JSON',
    extracted.length === 5 &&
      extracted[0].valid === true &&
      extracted[0].tool === 'read_file' &&
      extracted[0].isWrite === false &&
      extracted[1].valid === true &&
      extracted[1].tool === 'edit_file' &&
      extracted[1].project === 'alpha' &&
      extracted[1].arguments.old_text === '/a\\s+b/' &&
      extracted[1].arguments.new_text === 'line1\nline2' &&
      extracted[1].isWrite === true &&
      extracted[2].valid === true &&
      extracted[2].tool === 'list_directory' &&
      extracted[3].valid === true &&
      extracted[3].tool === 'git_status' &&
      extracted[4].valid === false &&
      extracted[4].error.includes('Malformed JSON'),
    JSON.stringify(extracted)
  );

  // 4b. Runaway generation loop detection (repeated </rebound_call> & hallucinated <rebound_results>)
  const loopClosing = P.detectRunawayLoop('<rebound_call>{"tool":"git_status","arguments":{}}</rebound_call>\n</rebound_call>\n</rebound_call>');
  const loopHalluc = P.detectRunawayLoop('<rebound_call>{"tool":"git_status","arguments":{}}</rebound_call>\n<rebound_results><result>fake</result></rebound_results>');
  const loopNormal = P.detectRunawayLoop('<rebound_call>{"tool":"git_status","arguments":{}}</rebound_call>');
  ok(
    'detectRunawayLoop catches repeated </rebound_call> and hallucinated <rebound_results> without false positives',
    loopClosing.runaway === true && loopHalluc.runaway === true && loopNormal.runaway === false,
    JSON.stringify({ loopClosing, loopHalluc, loopNormal })
  );

  // 5. Result formatting & section-aware water-fill truncation + Gemini Function Calling schema conversion
  const formatted = P.formatToolResults(
    [{ ok: true, tool: 'read_file', project: 'alpha', ms: 12, text: 'A'.repeat(2000) }],
    { maxCharsPerResult: 600, maxTotalChars: 1200 }
  );
  const batchRaw = [
    '===== [1] read_file =====\nSMALL_FIRST_FILE_INTACT',
    '===== [2] read_file =====\n' + 'B'.repeat(4000),
    '===== [3] read_file =====\nSMALL_MIDDLE_FILE_INTACT',
    '===== [4] read_file =====\nSMALL_LAST_FILE_INTACT',
  ].join('\n\n');
  const formattedBatch = P.formatToolResults(
    [{ ok: true, tool: 'batch_read', project: 'alpha', ms: 20, text: batchRaw }],
    { maxCharsPerResult: 1600, maxTotalChars: 2000 }
  );
  const fc = P.toGeminiFunctionDeclarations(fakeTools);
  const ansiClean = P.stripAnsiCodes('\u001b[2J\u001b[32mPASSED\u001b[0m');
  const numberedFile = Array.from({ length: 240 }, (_, i) => `${String(i + 1).padStart(4)} | const x_${i + 1} = "${'z'.repeat(40)}";`).join('\n');
  const truncLineAware = P.truncateSmart(numberedFile, 1600);
  const partialBatchText = '===== [1] edit_file =====\nERROR: old_text not found\n\n===== [2] execute_command =====\nExit code: 1\nBoom\n\n===== [3] git_status =====\n## main';
  const subStats = P.detectBatchSubErrors(partialBatchText);
  const formattedPartial = P.formatToolResults([
    { ok: true, tool: 'batch', project: 'alpha', ms: 55, text: `\u001b[31m${partialBatchText}\u001b[0m` },
  ]);
  const bigSingle = P.formatToolResults([
    { ok: true, tool: 'batch_read', project: 'alpha', ms: 30, text: 'K'.repeat(160000) },
  ]);
  ok(
    'formatToolResults truncates safely (220k budget, line-aware hints, ANSI strip, partial_error, batch idempotency, fenced JSON instructions, cross-world takeover lock)',
    formatted.includes('<rebound_results>') &&
      formatted.includes('truncated') &&
      formattedBatch.includes('SMALL_FIRST_FILE_INTACT') &&
      formattedBatch.includes('SMALL_MIDDLE_FILE_INTACT') &&
      formattedBatch.includes('SMALL_LAST_FILE_INTACT') &&
      formattedBatch.includes('truncated') &&
      ansiClean === 'PASSED' &&
      truncLineAware.includes('~lines ') &&
      truncLineAware.includes('read_file(offset=') &&
      subStats.subErrors === 2 &&
      subStats.subTotal === 3 &&
      formattedPartial.includes('status="partial_error"') &&
      formattedPartial.includes('errors="2/3"') &&
      !formattedPartial.includes('\u001b') &&
      !bigSingle.includes('truncated') &&
      P.supportsIdempotencyKey('batch') === true &&
      P.buildIdempotencyKey('7-abc', 0, 'batch', {}) === 'aistudio-7-abc-0' &&
      prompt.includes('```json') &&
      ctSrc.includes('rebound-aistudio-takeover') &&
      ctSrc.includes('reboundAistudioOwner') &&
      ctSrc.includes('PRESET_SEL_TAB_KEY') &&
      fc.length === 2 &&
      fc[0].parameters.type === 'OBJECT' &&
      fc[0].parameters.properties.path.type === 'STRING',
    JSON.stringify({ formattedLen: formatted.length, formattedBatchLen: formattedBatch.length, ansiClean, subStats })
  );

  // 6. Live extension-origin security check moved to Rust integration suite (`rust/tests/mcp_core.rs`).

  // 3.26.0: Auto-Continue smart wait ([REBOUND_WAIT:Ns], async cues, progressive backoff, pill countdown)
  {
    const wTag = AC.parseWaitDirective('Build launched. Will check output shortly. [REBOUND_WAIT:45s]');
    ok('parseWaitDirective parses [REBOUND_WAIT:45s]', wTag && wTag.waitSeconds === 45 && wTag.source === 'protocol_tag', JSON.stringify(wTag));

    const wMin = AC.parseWaitDirective('Deep research running [REBOUND_WAIT:2m]');
    ok('parseWaitDirective parses minute unit [REBOUND_WAIT:2m]', wMin && wMin.waitSeconds === 120, JSON.stringify(wMin));

    const wQuoted = AC.parseWaitDirective('Remember you can use `[REBOUND_WAIT:30s]` if needed.');
    ok('parseWaitDirective ignores backtick-quoted examples', wQuoted === null, JSON.stringify(wQuoted));

    const asyncFr = AC.detectAsyncProcessWaitCue('La g\u00e9n\u00e9ration est lanc\u00e9e, il faudra v\u00e9rifier plus tard quand ce sera termin\u00e9.', { defaultSec: 20, streak: 0, backoffEnabled: true });
    const asyncFr2 = AC.detectAsyncProcessWaitCue('La g\u00e9n\u00e9ration est toujours en cours, pas encore termin\u00e9e.', { defaultSec: 20, streak: 2, backoffEnabled: true });
    ok(
      'detectAsyncProcessWaitCue detects French check-later / in-progress cues and applies progressive backoff',
      asyncFr && asyncFr.waitSeconds === 20 && asyncFr2 && asyncFr2.waitSeconds === 45,
      JSON.stringify({ asyncFr, asyncFr2 })
    );

    const asyncDur = AC.detectAsyncProcessWaitCue('Please check back in 35 seconds once the render finishes.');
    ok('detectAsyncProcessWaitCue honors explicit wait duration in text', asyncDur && asyncDur.waitSeconds === 35, JSON.stringify(asyncDur));

    const dWait = AC.classifyTurnState(
      { isGenerating: false, hasConfirmButton: true, lastTurnText: 'G\u00e9n\u00e9ration lanc\u00e9e. Il va falloir v\u00e9rifier plus tard.' },
      { continueMode: 'until_done', asyncWaitDefaultSec: 25, asyncWaitStreak: 0, backoffEnabled: true }
    );
    ok(
      'classifyTurnState attaches delaySec even when confirm button is visible if async process is running',
      dWait.action === 'click_confirm' && dWait.delaySec === 25 && dWait.isAsyncWait === true,
      JSON.stringify(dWait)
    );

    const dMin = AC.classifyTurnState(
      { isGenerating: false, lastTurnText: '\u00c9tape 1 termin\u00e9e, je passe \u00e0 la suite.' },
      { continueMode: 'until_done', minDelaySec: 12 }
    );
    ok('classifyTurnState honors configurable minDelaySec', dMin.action === 'send_prompt' && dMin.delaySec === 12, JSON.stringify(dMin));

    const pillWait = AC.formatPillSummary({ enabled: true, status: 'cooldown', delayUntil: Date.now() + 18500, consecutiveCount: 2, maxConsecutive: 8 });
    ok('formatPillSummary renders Wait Ns countdown badge', /^Wait \d+s$/.test(pillWait.shortState), JSON.stringify(pillWait));

    // 3.26.0 audit hardening: FR cues, mcp_busy -> smart wait escalation, conversation scope isolation, stop/busy false-positive guards, square UI CSS
    ok(
      'hasExplicitContinueCue catches broadened FR cutoff & release phrases',
      AC.hasExplicitContinueCue("J'ai atteint la limite d'appels, on reprend juste apr\u00e8s.") &&
        AC.hasExplicitContinueCue('Il reste \u00e0 mettre \u00e0 jour le changelog et finaliser la release.') &&
        AC.hasExplicitContinueCue('Reste \u00e0 commiter, pousser, reconstruire et tester la version.') &&
        AC.hasExplicitContinueCue('Reste \u00e0 publier v3.26.0.'),
      'FR continue cue check'
    );

    const busyShort = AC.classifyTurnState(
      { isGenerating: false, lastTurnText: 'Build en cours...', groundTruth: { connectedServers: 1, runningJobs: 1, activeCalls: 0 } },
      { continueMode: 'until_done', mcpBusyElapsedMs: 4000, asyncWaitDefaultSec: 20 }
    );
    const busyLong = AC.classifyTurnState(
      { isGenerating: false, lastTurnText: 'Build toujours actif.', groundTruth: { connectedServers: 1, runningJobs: 1, activeCalls: 0 } },
      { continueMode: 'until_done', mcpBusyElapsedMs: 22000, asyncWaitDefaultSec: 20, asyncWaitStreak: 1, backoffEnabled: true }
    );
    ok(
      'classifyTurnState waits briefly on mcp_busy then escalates to smart wait with progressive backoff',
      busyShort.state === 'mcp_busy' && busyShort.action === 'wait' &&
        busyLong.action === 'send_prompt' && busyLong.delaySec === 30 && busyLong.isAsyncWait === true &&
        String(busyLong.delayReason || '').includes('mcp_busy_wait'),
      JSON.stringify({ busyShort, busyLong })
    );

    const busyWaitTag30 = AC.classifyTurnState(
      { isGenerating: false, lastTurnText: 'Job en cours. [REBOUND_WAIT:30s]', groundTruth: { connectedServers: 1, runningJobs: 1, activeCalls: 0 } },
      { continueMode: 'until_done', mcpBusyElapsedMs: 22000, asyncWaitDefaultSec: 20, asyncWaitStreak: 4, backoffEnabled: true }
    );
    const busyWaitTag5 = AC.classifyTurnState(
      { isGenerating: false, lastTurnText: 'Job en cours. [REBOUND_WAIT:5s]', groundTruth: { connectedServers: 1, runningJobs: 1, activeCalls: 0 } },
      { continueMode: 'until_done', mcpBusyElapsedMs: 22000, asyncWaitDefaultSec: 20, asyncWaitStreak: 4, backoffEnabled: true }
    );
    const busyWaitTagMinDelay = AC.classifyTurnState(
      { isGenerating: false, lastTurnText: 'Job en cours. [REBOUND_WAIT:30s]', groundTruth: { connectedServers: 1, runningJobs: 1, activeCalls: 0 } },
      { continueMode: 'until_done', mcpBusyElapsedMs: 22000, minDelaySec: 45, asyncWaitDefaultSec: 20, asyncWaitStreak: 4, backoffEnabled: true }
    );
    ok(
      'classifyTurnState lets explicit [REBOUND_WAIT:Ns] take precedence over mcp_busy_wait backoff while preserving minDelaySec',
      busyWaitTag30.action === 'send_prompt' && busyWaitTag30.delaySec === 30 &&
        busyWaitTag30.delayReason === 'protocol_wait (30s)' && busyWaitTag30.isAsyncWait === true &&
        busyWaitTag5.action === 'send_prompt' && busyWaitTag5.delaySec === 5 &&
        busyWaitTag5.delayReason === 'protocol_wait (5s)' && busyWaitTag5.isAsyncWait === true &&
        busyWaitTagMinDelay.action === 'send_prompt' && busyWaitTagMinDelay.delaySec === 45 &&
        busyWaitTagMinDelay.delayReason === 'min_delay (45s)' && busyWaitTagMinDelay.isAsyncWait === true,
      JSON.stringify({ busyWaitTag30, busyWaitTag5, busyWaitTagMinDelay })
    );

    const emptyWithPlan = AC.classifyTurnState(
      { isGenerating: false, lastTurnText: '', groundTruth: { connectedServers: 1, hasPlan: true, totalSteps: 3, remainingSteps: 2, blockedSteps: 0 } },
      { continueMode: 'until_done' }
    );
    ok(
      'classifyTurnState stays idle on empty chat even when another project has an active plan',
      emptyWithPlan.state === 'idle' && emptyWithPlan.action === 'wait',
      JSON.stringify(emptyWithPlan)
    );

    ok(
      'conversation scope helpers allow new-chat transitions and block cross-conversation switches',
      AC.isSameConversationUrl('https://gemini.google.com/app', 'https://gemini.google.com/app/abc123') === true &&
        AC.isSameConversationUrl('https://gemini.google.com/gem/mygem', 'https://gemini.google.com/gem/mygem/chat9') === true &&
        AC.isSameConversationUrl('https://gemini.google.com/app/abc123', 'https://gemini.google.com/app/def456') === false &&
        AC.isSameConversationUrl('https://gemini.google.com/app/abc123', 'https://gemini.google.com/app') === false,
      'conversation scope check'
    );

    const acSrc = fs.readFileSync(path.join(ROOT, 'extensions/aistudio-bridge/autocontinue.js'), 'utf8');
    const cssSrc = fs.readFileSync(path.join(ROOT, 'interface/app.css'), 'utf8');
    ok(
      'autocontinue.js guards stop/busy false positives & pauses on conversation switch',
      acSrc.includes('guardConversationScope') &&
        acSrc.includes('Paused: switched conversation') &&
        acSrc.includes('lastTurnHasActions') &&
        !acSrc.includes("svg rect')"),
      'autocontinue.js source guards'
    );
    ok(
      'app.css keeps #brand-version visible on small square windows and keeps geo-square .studio-topbar single-row',
      !cssSrc.includes('.brand-version { display: none; }') &&
        cssSrc.includes('body.geo-square .studio-topbar {') &&
        cssSrc.includes('flex-direction: row;') &&
        cssSrc.includes('.barre-statut-pill #barre-tunnel-txt { display: none; }'),
      'app.css small-square layout guards'
    );
  }

  // 3.26.0: AI Studio self-control meta-tools & live <aistudio_state /> metadata injection
  {
    ok(
      'protocol exposes all AI Studio self-control meta-tools',
      Array.isArray(P.AISTUDIO_META_TOOLS) &&
        P.AISTUDIO_META_TOOLS.length >= 10 &&
        P.isAiStudioMetaTool('aistudio_get_state') &&
        P.isAiStudioMetaTool('aistudio_list_models') &&
        P.isAiStudioMetaTool('aistudio_configure') &&
        P.isAiStudioMetaTool('aistudio_apply_profile') &&
        P.isAiStudioMetaTool('aistudio_ui_action') &&
        P.isAiStudioMetaTool('aistudio_attach_files') &&
        P.isAiStudioMetaTool('aistudio_sync_native_fc') &&
        P.isAiStudioMetaTool('aistudio_set_settings') &&
        P.isAiStudioMetaTool('aistudio_branch_handoff') &&
        P.isAiStudioMetaTool('aistudio_spawn_swarm') &&
        !P.isAiStudioMetaTool('read_file')
    );

    const sys = P.buildSystemInstructions({
      projects: [{ id: 'p1', name: 'demo', folder: 'D:/demo', enabled: true, connected: true }],
      toolsByProject: { p1: [{ name: 'read_file', description: 'Read file', inputSchema: { type: 'object', properties: { path: { type: 'string' } }, required: ['path'] } }] },
    });
    ok(
      'buildSystemInstructions documents AI Studio self-control meta-tools',
      sys.includes('## AI Studio self-control tools') && sys.includes('aistudio_configure') && sys.includes('aistudio_spawn_swarm')
    );

    const fcDecls = P.buildGeminiFunctionDeclarationsForProjects(
      [{ id: 'p1', name: 'demo', enabled: true, connected: true }],
      { p1: [{ name: 'read_file', description: 'Read file', inputSchema: { type: 'object', properties: { path: { type: 'string' } } } }] }
    );
    ok(
      'buildGeminiFunctionDeclarationsForProjects includes AI Studio self-control meta-tools',
      fcDecls.some(d => d.name === 'aistudio_configure') && fcDecls.some(d => d.name === 'aistudio_apply_profile')
    );

    const formattedWithMeta = P.formatToolResults(
      [{ ok: true, tool: 'read_file', project: 'demo', ms: 12, text: 'hello' }],
      {
        stateMeta: {
          model: 'gemini-3-pro',
          profile: 'deep_code',
          thinkingLevel: 'high',
          temperature: 0.15,
          outputLength: 65536,
          outputMax: 65536,
          tools: { googleSearch: true, codeExecution: false },
          context: { used: 42000, limit: 1048576, pct: 4.0 },
          surface: 'chat',
        },
      }
    );
    ok(
      'formatToolResults injects live <aistudio_state ... /> metadata tag',
      formattedWithMeta.includes('<aistudio_state ') &&
        formattedWithMeta.includes('model="gemini-3-pro"') &&
        formattedWithMeta.includes('tools_on="googleSearch"') &&
        formattedWithMeta.includes('context="42000/1048576 (4%)"'),
      formattedWithMeta.slice(0, 300)
    );

    const contentSrc = fs.readFileSync(path.join(ROOT, 'extensions/aistudio-bridge/content.js'), 'utf8');
    const bgSrc = fs.readFileSync(path.join(ROOT, 'extensions/aistudio-bridge/background.js'), 'utf8');
    ok(
      'content.js normalizes CRLF in submitPromptToAiStudio, wakes Angular via CDP_INSERT_TEXT, and catches executeAndReply errors',
      !contentSrc.includes("const BRIDGE_VERSION = '3.25.0';") &&
        contentSrc.includes('normalizeComposerText') &&
        contentSrc.includes("replace(/\\r\\n?/g, '\\n')") &&
        contentSrc.includes('hadWrittenText') &&
        contentSrc.includes("type: 'CDP_INSERT_TEXT'") &&
        contentSrc.includes('return didSubmit();') &&
        contentSrc.includes('compactResults: !hasMetaCalls && !hasNativeWidgets') &&
        contentSrc.includes('executeAndReply failed:'),
      'content.js return-chain reliability guards'
    );
    ok(
      'background.js honors compactResults after formatting tool results',
      bgSrc.includes('if (msg && msg.compactResults)'),
      'background.js compactResults guard'
    );

    // 3.29.1: strict per-tab MCP groundTruth scoping (no cross-chat plan leak), [REBOUND_ASK]/[REBOUND_DONE] precedence & no done-state draft hijack
    const multiServerGt = {
      connectedServers: 2,
      hasPlan: true,
      totalSteps: 6,
      doneSteps: 5,
      remainingSteps: 1,
      nextStepTitle: 'Commit & push to origin/durci and publish public release v3.29.0',
      projects: [
        { name: 'rebound-mcp', folder: 'D:/dev/rebound-mcp', port: 9494 },
        { name: 'kit-proj', folder: 'D:/dev/kit-proj', port: 9495 },
      ],
      servers: [
        {
          port: 9494,
          name: 'rebound-mcp',
          folder: 'D:/dev/rebound-mcp',
          runningJobs: 0,
          activeCalls: 0,
          pendingAccessCount: 0,
          hasPlan: true,
          totalSteps: 6,
          doneSteps: 5,
          remainingSteps: 1,
          blockedSteps: 0,
          nextStepTitle: 'Commit & push to origin/durci and publish public release v3.29.0',
          sessionTitles: ['Debug AI Studio Bridge'],
        },
        {
          port: 9495,
          name: 'kit-proj',
          folder: 'D:/dev/kit-proj',
          runningJobs: 0,
          activeCalls: 0,
          pendingAccessCount: 0,
          hasPlan: false,
          totalSteps: 0,
          doneSteps: 0,
          remainingSteps: 0,
          blockedSteps: 0,
          nextStepTitle: '',
          sessionTitles: [],
        },
      ],
    };
    const scopedUnrelated = AC.resolveScopedGroundTruth(multiServerGt, {
      projectScope: 'auto',
      chatTitle: 'Menage et kit',
      lastTurnText: 'Reste a reemballer kit.ps1 et actualiser NEXT_SESSION.md.',
    });
    const promptUnrelated = AC.buildContinuationPrompt(
      { lastTurnText: 'Reste a reemballer kit.ps1.', groundTruth: scopedUnrelated },
      {},
      1
    );
    const scopedMatched = AC.resolveScopedGroundTruth(multiServerGt, {
      projectScope: 'auto',
      chatTitle: 'Debug AI Studio Bridge',
      lastTurnText: 'Etape 5 terminee.',
    });
    const promptMatched = AC.buildContinuationPrompt(
      { lastTurnText: 'Etape 5 terminee.', groundTruth: scopedMatched },
      {},
      4
    );
    const scopedDomOnly = AC.resolveScopedGroundTruth(multiServerGt, {
      projectScope: 'none',
      chatTitle: 'Debug AI Studio Bridge',
      lastTurnText: 'rebound-mcp',
    });
    const stAskWinsOverContinue = AC.classifyTurnState(
      {
        isGenerating: false,
        hasConfirmButton: true,
        lastTurnText: 'Souhaites-tu que j\u2019applique ce correctif maintenant ?\n[REBOUND_ASK]',
      },
      { continueMode: 'until_done' }
    );
    const stDoneTagWins = AC.classifyTurnState(
      {
        isGenerating: false,
        hasConfirmButton: true,
        lastTurnText: 'Prochaine etape facultative : copier le binaire.\n[REBOUND_DONE]',
      },
      { continueMode: 'until_done' }
    );
    const acSrc291 = fs.readFileSync(path.join(ROOT, 'extensions/aistudio-bridge/autocontinue.js'), 'utf8');
    ok(
      'autocontinue 3.29.1 isolates MCP groundTruth per tab/chat, enforces [REBOUND_ASK]/[REBOUND_DONE] precedence, and never prefixes drafts after done',
      scopedUnrelated.scopeMatched === false &&
        scopedUnrelated.hasPlan === false &&
        scopedUnrelated.nextStepTitle === '' &&
        !promptUnrelated.includes('v3.29.0') &&
        scopedMatched.scopeMatched === true &&
        scopedMatched.matchedProject === 'rebound-mcp' &&
        promptMatched.includes('publish public release v3.29.0') &&
        scopedDomOnly.scopeMode === 'none' &&
        scopedDomOnly.connectedServers === 0 &&
        stAskWinsOverContinue.action === 'stop' &&
        stAskWinsOverContinue.reason === 'needs_user_input' &&
        stDoneTagWins.action === 'stop' &&
        stDoneTagWins.reason === 'explicit_completion' &&
        !acSrc291.includes("reason: 'queued_composer_draft'"),
      JSON.stringify({ scopedUnrelated, scopedMatched, stAskWinsOverContinue, stDoneTagWins })
    );

    // 3.31.0: configurable presets (zero hardcoded 25-turn cap), custom profiles, readToggleState fix, human-control meta-tools & virtual cursor wiring
    const hasUnlimitedPreset = Array.isArray(P.TURN_LIMIT_PRESETS) && P.TURN_LIMIT_PRESETS.some(pr => pr.value === 0);
    const metaNames = new Set((P.AISTUDIO_META_TOOLS || []).map(t => t.name));
    const hasAllHumanMeta = [
      'aistudio_get_state',
      'aistudio_list_models',
      'aistudio_configure',
      'aistudio_apply_profile',
      'aistudio_ui_action',
      'aistudio_attach_files',
      'aistudio_sync_native_fc',
      'aistudio_set_settings',
      'aistudio_branch_handoff',
      'aistudio_spawn_swarm',
    ].every(n => metaNames.has(n));
    const customList = PWR.listAgentProfiles([
      { id: 'my_custom', label: 'My Custom', thinking: 'low', temperature: 0.25, topP: 0.9, googleSearch: true },
    ]);
    const fetchedCustom = PWR.getAgentProfile('my_custom', customList);
    const earlyHealth = PWR.evaluateContextHealth(550000, 1000000, { warnPct: 50, criticalPct: 70 });
    const lateHealth = PWR.evaluateContextHealth(550000, 1000000, { warnPct: 75, criticalPct: 90 });
    // Regression check: readToggleState must read `found.checked` without crashing on { el, checked }
    const fakeSwitch = {
      isConnected: true,
      tagName: 'MAT-SLIDE-TOGGLE',
      textContent: 'Grounding with Google Search',
      getAttribute: k => (k === 'aria-checked' ? 'true' : ''),
      getClientRects: () => [{ width: 20, height: 10 }],
      getBoundingClientRect: () => ({ left: 10, top: 10, width: 20, height: 10 }),
      closest: () => null,
      querySelector: () => null,
    };
    const fakeDoc = { querySelectorAll: () => [fakeSwitch] };
    const toggleVal = PWR.readToggleState(fakeDoc, /google search/i);
    const stateTagUnlimited = P.formatStateMetaTag({
      model: 'gemini-3-pro',
      thinkingLevel: 'high',
      topP: 0.92,
      mediaResolution: 'high',
      turns: { used: 31, max: 0 },
    });
    const wrapNotice25 = P.buildTurnLimitWrapUpNotice(25, 25);
    const wrapNoticeMid = P.buildTurnLimitWrapUpNotice(10, 25);
    const wrapNoticeUnl = P.buildTurnLimitWrapUpNotice(50, 0);
    ok(
      'v3.31.0 presets (including Unlimited=0), custom profiles, configurable context thresholds, readToggleState fix, turn-limit wrap-up notice & human-control meta-tools work',
      hasUnlimitedPreset &&
        Array.isArray(P.TURN_DELAY_PRESETS) && P.TURN_DELAY_PRESETS.length >= 3 &&
        Array.isArray(P.RESULT_BUDGET_PRESETS) && P.RESULT_BUDGET_PRESETS.length >= 3 &&
        hasAllHumanMeta &&
        Boolean(fetchedCustom && fetchedCustom.custom && fetchedCustom.topP === 0.9) &&
        earlyHealth.level === 'warn' &&
        lateHealth.level === 'ok' &&
        toggleVal === true &&
        stateTagUnlimited.includes('top_p="0.92"') &&
        stateTagUnlimited.includes('media_res="high"') &&
        stateTagUnlimited.includes('turns="31/unlimited"') &&
        wrapNotice25.includes('TURN LIMIT REACHED (25/25)') &&
        wrapNotice25.includes('Wrap up cleanly for the next session') &&
        wrapNoticeMid === '' &&
        wrapNoticeUnl === '' &&
        contentSrc.includes('function getTurnCap()') &&
        contentSrc.includes('maxTurns > 0 && consecutiveAutoTurns >= maxTurns') &&
        contentSrc.includes('buildTurnLimitWrapUpNotice') &&
        contentSrc.includes('aistudio_ui_action') &&
        contentSrc.includes('aistudio_attach_files') &&
        contentSrc.includes('setHumanActor'),
      JSON.stringify({ hasUnlimitedPreset, hasAllHumanMeta, toggleVal, earlyHealth, lateHealth, stateTagUnlimited, wrapNotice25 })
    );

    // Built-in /rebound-harness button + confirmation prompt in both autocontinue.js & content.js
    const harnessPromptProj = AC.buildHarnessCommandPrompt('rebound-mcp');
    const harnessPromptGen = AC.buildHarnessCommandPrompt('');
    ok(
      'built-in /rebound-harness button with confirmation prompt & auto-submit is wired in autocontinue.js and content.js',
      AC.HARNESS_COMMAND === '/rebound-harness' &&
        harnessPromptProj.includes('/rebound-harness') &&
        harnessPromptProj.includes('rebound-mcp') &&
        harnessPromptProj.includes('use_skill(name="rebound-harness")') &&
        harnessPromptGen.includes('/rebound-harness') &&
        acSrc291.includes("textContent: 'Setup Harness'") &&
        acSrc291.includes('Confirm sending ${HARNESS_COMMAND} prompt?') &&
        acSrc291.includes('harnessConfirmOpen') &&
        contentSrc.includes("'Setup Harness'") &&
        contentSrc.includes('Confirm sending ${HARNESS_COMMAND} prompt?') &&
        contentSrc.includes('harnessConfirmOpen') &&
        contentSrc.includes('submitPromptToAiStudio(promptText, [])'),
      JSON.stringify({ harnessPromptProj, harnessPromptGen })
    );

    // Auto session wrap-up at >=90% quota (ON by default, anti-model-degradation)
    const qWrap89 = P.buildSessionQuotaWrapUpNotice(89, 90, 'context_89pct');
    const qWrap92 = P.buildSessionQuotaWrapUpNotice(92, 90, 'context_92pct');
    const acWrapOff = AC.buildContinuationPrompt({ lastTurnText: 'Step 2 complete.' }, { maxConsecutive: 10 }, 5);
    const acWrap90 = AC.buildContinuationPrompt({ lastTurnText: 'Step 8 complete.' }, { maxConsecutive: 10 }, 9);
    const acWrapDisabled = AC.buildContinuationPrompt({ lastTurnText: 'Step 8 complete.' }, { maxConsecutive: 10, autoWrapUpEnabled: false }, 9);
    ok(
      'auto session wrap-up at >=90% quota is ON by default in protocol.js, content.js, background.js, and autocontinue.js',
      AC.DEFAULT_CONFIG.autoWrapUpEnabled === true &&
        AC.DEFAULT_CONFIG.autoWrapUpPct === 90 &&
        qWrap89 === '' &&
        qWrap92.includes('type="session_quota_wrap_up"') &&
        qWrap92.includes('[REBOUND_DONE]') &&
        !acWrapOff.includes('Auto session wrap-up') &&
        acWrap90.includes('Auto session wrap-up (90% >= 90%') &&
        acWrap90.includes('[REBOUND_DONE]') &&
        !acWrapDisabled.includes('Auto session wrap-up') &&
        contentSrc.includes('buildSessionQuotaWrapUpNotice') &&
        contentSrc.includes('autoWrapUpEnabled'),
      JSON.stringify({ qWrap89, qWrap92, acWrap90, acWrapDisabled })
    );

    // Extension self-update: semver comparator, anti-loop reload guard, alarms/scripting permissions & hot tab re-injection
    const bgSrcUpd = fs.readFileSync(path.join(EXT_DIR, 'background.js'), 'utf8');
    const popSrcUpd = fs.readFileSync(path.join(EXT_DIR, 'popup.js'), 'utf8');
    const pSame = P.planExtensionAutoReload({ runningVersion: '3.32.2', targetVersion: '3.32.2', nowMs: 1000 });
    const p1 = P.planExtensionAutoReload({ runningVersion: '3.32.1', targetVersion: '3.32.2', nowMs: 1000 });
    const p2 = P.planExtensionAutoReload({ runningVersion: '3.32.1', targetVersion: '3.32.2', guardState: p1.nextGuard, nowMs: 2000 });
    const p3 = P.planExtensionAutoReload({ runningVersion: '3.32.1', targetVersion: '3.32.2', guardState: p2.nextGuard, nowMs: 3000 });
    const pAfterWin = P.planExtensionAutoReload({ runningVersion: '3.32.1', targetVersion: '3.32.2', guardState: p3.nextGuard, nowMs: 700000 });
    ok(
      'extension self-update: compareSemver, anti-loop reload guard, alarms/scripting manifest perms & hot tab reinjection wired',
      P.compareSemver('3.32.2', '3.32.1') === 1 &&
        P.compareSemver('3.32.1', '3.32.1') === 0 &&
        P.compareSemver('3.31.9', '3.32.0') === -1 &&
        pSame.shouldReload === false && pSame.reason === 'up_to_date' &&
        p1.shouldReload === true && p1.nextGuard.attempts === 1 &&
        p2.shouldReload === true && p2.nextGuard.attempts === 2 &&
        p3.shouldReload === false && p3.reason === 'loop_guard' &&
        pAfterWin.shouldReload === true &&
        manifest.permissions.includes('alarms') &&
        manifest.permissions.includes('scripting') &&
        bgSrcUpd.includes('checkForExtensionUpdate') &&
        bgSrcUpd.includes('chrome.runtime.reload()') &&
        bgSrcUpd.includes('reinjectSupportedTabs') &&
        popSrcUpd.includes('RELOAD_EXTENSION'),
      JSON.stringify({ pSame, p1, p2, p3, pAfterWin })
    );

    // v3.34.0: 2026 models/profiles, xhigh thinking, transient error auto-retry + fallback, bidirectional media meta-tools & multi-project schema guard
    const allProfs34 = PWR.listAgentProfiles();
    const imgProf = PWR.getAgentProfile('image_gen');
    const imgAlias = PWR.getAgentProfile('nano_banana');
    const dbgProf34 = PWR.getAgentProfile('debug_audit');
    const errUnavail = PWR.detectTransientTurnError("Model isn't available right now. Please wait a minute and try again.");
    const errQuota = PWR.detectTransientTurnError('Resource exhausted: 429 quota exceeded');
    const errCodeBlock = PWR.detectTransientTurnError('```js\nconst msg = "Model isn\'t available right now";\n```');
    const errCallTag = PWR.detectTransientTurnError('<rebound_call>{"tool":"read_file"}</rebound_call>');
    const fb1 = PWR.pickNextFallbackModel('Gemini 4 Neon', []);
    const fb2 = PWR.pickNextFallbackModel('Gemini 4 Neon', ['gemini 4 hydrogen']);
    const fakeRerunBtn = {
      isConnected: true,
      disabled: false,
      textContent: '',
      getAttribute: k => (k === 'aria-label' ? 'Rerun this turn' : ''),
      getClientRects: () => [{ width: 20, height: 20 }],
      getBoundingClientRect: () => ({ left: 5, top: 5, width: 20, height: 20 }),
      closest: () => null,
      querySelector: () => null,
    };
    const fakeFailedTurn = { querySelectorAll: () => [fakeRerunBtn], previousElementSibling: null };
    const foundRerun = PWR.findTurnRerunButton(fakeFailedTurn, {});
    const metaDeclsMulti = P.toGeminiFunctionDeclarations([], {
      projectNames: ['alpha', 'beta'],
      includeMetaTools: true,
    });
    const getStateDecl = metaDeclsMulti.find(d => d.name === 'aistudio_get_state');
    const attachDecl = metaDeclsMulti.find(d => d.name === 'aistudio_attach_files');
    const extractDecl = metaDeclsMulti.find(d => d.name === 'aistudio_extract_media');
    const genMediaDecl = metaDeclsMulti.find(d => d.name === 'aistudio_generate_media');
    const mrImg = PWR.recommendedMediaResolutionForFiles([{ filename: 'shot.png', mimeType: 'image/png' }]);
    const mrDocx = PWR.recommendedMediaResolutionForFiles([{ filename: 'spec.docx' }]);
    const mrVid = PWR.recommendedMediaResolutionForFiles([{ filename: 'demo.mp4' }]);
    ok(
      'v3.34.0: 2026 profiles (image_gen + xhigh), transient error auto-retry & fallback, media meta-tools, and non-required project on meta-tools work',
      allProfs34.length === 6 &&
        imgProf && imgProf.maxOutputTokens === null &&
        imgAlias && imgAlias.id === 'image_gen' &&
        dbgProf34 && dbgProf34.thinking === 'xhigh' &&
        errUnavail.matched === true && errUnavail.kind === 'unavailable' && errUnavail.waitSec === 45 &&
        errQuota.matched === true && errQuota.kind === 'quota' &&
        errCodeBlock.matched === false &&
        errCallTag.matched === false &&
        fb1 === 'gemini 4 hydrogen' &&
        fb2 === 'gemini 3.8 flash' &&
        foundRerun === fakeRerunBtn &&
        getStateDecl && !getStateDecl.parameters &&
        attachDecl && (!attachDecl.parameters.required || !attachDecl.parameters.required.includes('project')) &&
        Boolean(extractDecl) && Boolean(genMediaDecl) &&
        mrImg === 'high' && mrDocx === 'medium' && mrVid === 'low' &&
        contentSrc.includes('runTransientErrorRecovery') &&
        contentSrc.includes('extractAndSaveLatestMedia') &&
        contentSrc.includes('CDP_ATTACH_FILES') &&
        bgSrcUpd.includes('telemetry-main.js'),
      JSON.stringify({ errUnavail, errQuota, fb1, fb2, mrImg, mrDocx, mrVid })
    );
    // v3.34.1: SuperMatt audit fixes (setSelectSettingDom row scoping, renderPill non-destructive ticks, Multi /api/scene-capture, shared badge/hunk helpers, TextEncoder MIME attach)
    const fakeUnrelatedBtn = {
      isConnected: true,
      disabled: false,
      textContent: '1K tokens preview',
      getAttribute: () => '',
      getClientRects: () => [{ width: 40, height: 20 }],
      getBoundingClientRect: () => ({ left: 0, top: 0, width: 40, height: 20 }),
      closest: () => null,
      click() { this.clicked = true; },
    };
    const fakeDocNoMatchingRow = {
      querySelectorAll: sel => (sel.includes('button') ? [fakeUnrelatedBtn] : []),
    };
    const selGuardRes = await PWR.setSelectSettingDom(fakeDocNoMatchingRow, /image\s*size/i, '1K');
    const appJsSrc = fs.readFileSync(path.join(__dirname, 'interface', 'app.js'), 'utf8');
    const acSrc = fs.readFileSync(path.join(__dirname, 'extensions', 'aistudio-bridge', 'autocontinue.js'), 'utf8');
    // Verify humanClick never fires a blind CDP surface click when the target is occluded by the pill/overlay; falls back to direct el.click().
    let cdpClickCount = 0;
    let domFallbackClicked = false;
    PWR.setHumanActor(async msg => {
      if (msg && msg.type === 'CDP_CLICK_POINT') cdpClickCount++;
      return { ok: true };
    });
    const prevDoc = global.document;
    const prevWin = global.window;
    const fakeHost = {
      id: 'rebound-aistudio-host',
      attrs: {},
      setAttribute(k, v) { this.attrs[k] = v; },
      removeAttribute(k) { delete this.attrs[k]; },
      closest(s) { return s.includes('rebound-aistudio-host') ? this : null; },
    };
    const fakeTargetBtn = {
      getBoundingClientRect: () => ({ left: 100, top: 100, width: 40, height: 24 }),
      contains: () => false,
      click() { domFallbackClicked = true; },
    };
    global.window = { innerWidth: 1280, innerHeight: 800, screenX: 0, screenY: 0, outerWidth: 1280, outerHeight: 800, devicePixelRatio: 1 };
    global.document = {
      hidden: false,
      querySelectorAll: () => [fakeHost],
      elementFromPoint: () => fakeHost, // occluded by pill/drawer
    };
    const clickRes = await PWR.humanClick(fakeTargetBtn);
    PWR.setHumanActor(null);
    if (prevDoc === undefined) delete global.document; else global.document = prevDoc;
    if (prevWin === undefined) delete global.window; else global.window = prevWin;

    ok(
      'v3.34.1: SuperMatt audit fixes + humanClick passthrough/occlusion guard, segmented mode buttons & AI Studio pill above chat bar',
      selGuardRes && selGuardRes.found === false && !fakeUnrelatedBtn.clicked &&
        clickRes === true && cdpClickCount === 0 && domFallbackClicked === true &&
        !('data-rebound-passthrough' in fakeHost.attrs) &&
        contentSrc.includes('function renderPill()') &&
        contentSrc.includes('function positionWrapAboveChatBar(') &&
        contentSrc.includes('data-rebound-passthrough="1"') &&
        contentSrc.includes('seg-modes') &&
        contentSrc.includes('activeMediaTask.saving') &&
        acSrc.includes('data-rebound-passthrough="1"') &&
        acSrc.includes('seg-modes') &&
        !bgSrcUpd.includes('unescape(encodeURIComponent(') &&
        bgSrcUpd.includes('new TextEncoder().encode(cleanText)') &&
        bgSrcUpd.includes('stripReadFileFormatting') &&
        !appJsSrc.includes('/api/capture/${') &&
        appJsSrc.includes('/api/scene-capture?name=') &&
        appJsSrc.includes('function appliquerBadgeModeEditeur(') &&
        appJsSrc.includes('function collecterHunksEditeur(') &&
        appJsSrc.includes('refs.status.hidden = !showStatusPill') &&
        fs.readFileSync(path.join(__dirname, 'interface', 'app.css'), 'utf8').includes('.multi-tile-status[hidden]'),
      JSON.stringify({ selGuardRes, clicked: !!fakeUnrelatedBtn.clicked, clickRes, cdpClickCount, domFallbackClicked })
    );

    // Gemini Web Auto-Attach (MCP queue + [REBOUND_ATTACH]) & Media Extraction ([REBOUND_EXTRACT])
    const attParsed = AC.parseAttachDirectives(
      'Regarde ```\n[REBOUND_ATTACH: ignored.png]\n``` et `[REBOUND_ATTACH: quoted.png]` puis [REBOUND_ATTACH: shots/ui.png, spec.pdf, shots/ui.png, @latest-capture]'
    );
    const exDefault = AC.parseExtractDirectives('Render ready. [REBOUND_EXTRACT]');
    const exFile = AC.parseExtractDirectives('Image ready. [REBOUND_EXTRACT: assets/hero/banner.png]');
    const exDir = AC.parseExtractDirectives('Export `[REBOUND_EXTRACT: quoted/no.png]` -> [REBOUND_EXTRACT: exports/renders]');
    const rawGtAtt = {
      connectedServers: 2,
      servers: [
        {
          port: 9011,
          name: 'alpha-proj',
          folder: 'D:/work/alpha-proj',
          sessionTitles: ['UI Audit'],
          pendingAttachments: [
            { id: 101, kind: 'project', path: 'shots/screen.png', mimeType: 'image/png' },
            { id: 102, kind: 'capture', path: 'vm_1.png', mimeType: 'image/png' },
          ],
        },
        {
          port: 9012,
          name: 'beta-proj',
          folder: 'D:/work/beta-proj',
          sessionTitles: ['Other Chat'],
          pendingAttachments: [
            { id: 201, kind: 'project', path: 'beta.png', mimeType: 'image/png' },
          ],
        },
      ],
    };
    const scopedAlpha = AC.resolveScopedGroundTruth(rawGtAtt, { projectScope: 'auto', chatTitle: 'UI Audit', lastTurnText: '' });
    const scopedUnmatched = AC.resolveScopedGroundTruth(rawGtAtt, { projectScope: 'auto', chatTitle: 'Random Recipe', lastTurnText: '' });
    const colUnmatched = AC.collectPendingAttachments(scopedUnmatched, new Set());
    const colAlpha = AC.collectPendingAttachments(scopedAlpha, new Set([101]));
    const dAutoAtt = AC.classifyTurnState(
      { isGenerating: false, lastTurnText: 'Just read the screenshot.', groundTruth: scopedAlpha },
      { previousTexts: [], consecutiveCount: 0, maxConsecutive: 8, continueMode: 'cues_only', consumedAttachmentIds: new Set() }
    );
    const dAutoAttLoopGuard = AC.classifyTurnState(
      { isGenerating: false, lastTurnText: 'Just read the screenshot.', groundTruth: scopedAlpha },
      { previousTexts: [], consecutiveCount: 0, maxConsecutive: 8, continueMode: 'cues_only', consumedAttachmentIds: new Set([101, 102]) }
    );
    const dTagAtt = AC.classifyTurnState(
      { isGenerating: false, lastTurnText: 'Please attach the diagram [REBOUND_ATTACH: docs/arch.png]', groundTruth: scopedUnmatched },
      { previousTexts: [], consecutiveCount: 0, maxConsecutive: 8, continueMode: 'cues_only' }
    );
    const dExtractDone = AC.classifyTurnState(
      { isGenerating: false, lastTurnText: 'Image generated. [REBOUND_EXTRACT: out/pic.png] [REBOUND_DONE]', groundTruth: scopedAlpha },
      { previousTexts: [], consecutiveCount: 0, maxConsecutive: 8, continueMode: 'until_done' }
    );
    const dAskBeatsAtt = AC.classifyTurnState(
      { isGenerating: false, lastTurnText: 'Which variant do you prefer? [REBOUND_ASK]', groundTruth: scopedAlpha },
      { previousTexts: [], consecutiveCount: 0, maxConsecutive: 8, continueMode: 'until_done', consumedAttachmentIds: new Set() }
    );
    const fakeMediaTurn = {
      querySelectorAll(sel) {
        if (sel === 'img') {
          return [
            { src: 'data:image/png;base64,iVBORw0KGgo=', naturalWidth: 512, naturalHeight: 512, className: 'generated', getAttribute: () => '', closest: () => null },
            { src: 'data:image/png;base64,AAAA', naturalWidth: 24, naturalHeight: 24, className: 'avatar', getAttribute: () => 'user avatar', closest: () => null },
          ];
        }
        if (sel === 'svg') {
          return [
            { outerHTML: '<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200">' + '<rect x="0" y="0" width="200" height="200" fill="red"/>'.repeat(3) + '</svg>', getBoundingClientRect: () => ({ width: 200, height: 200 }), closest: () => null },
            { outerHTML: '<svg><path d="M0 0"/></svg>', getBoundingClientRect: () => ({ width: 20, height: 20 }), closest: () => null },
          ];
        }
        return [];
      },
    };
    const extractedDom = await AC.extractMediaFromTurnDom(fakeMediaTurn, { filenamePrefix: 'hero' });
    const pillAtt = AC.formatPillSummary({ enabled: true, status: 'attaching', consecutiveCount: 1, maxConsecutive: 8 });
    const pillExt = AC.formatPillSummary({ enabled: true, status: 'extracting', consecutiveCount: 1, maxConsecutive: 8 });

    ok(
      'Gemini Web Auto-Attach (MCP queue + [REBOUND_ATTACH]) & Media Extraction ([REBOUND_EXTRACT]) work with tab scoping and loop guards',
      attParsed && attParsed.paths.length === 2 && attParsed.paths[0] === 'shots/ui.png' && attParsed.paths[1] === 'spec.pdf' && attParsed.includeLatestStudioMedia === true &&
        exDefault && exDefault.outputDir === 'gemini-media' && exDefault.filenamePrefix === 'gemini-asset' &&
        exFile && exFile.outputDir === 'assets/hero' && exFile.filenamePrefix === 'banner' &&
        exDir && exDir.outputDir === 'exports/renders' &&
        scopedAlpha.pendingAttachments.length === 2 &&
        colUnmatched.ids.length === 0 &&
        colAlpha.ids.length === 1 && colAlpha.capturePaths[0] === 'vm_1.png' &&
        dAutoAtt.action === 'attach_and_send' && dAutoAtt.reason === 'mcp_auto_attach' &&
        dAutoAtt.attachPaths[0] === 'shots/screen.png' && dAutoAtt.capturePaths[0] === 'vm_1.png' &&
        dAutoAttLoopGuard.action === 'stop' &&
        dTagAtt.action === 'attach_and_send' && dTagAtt.reason === 'protocol_attach' && dTagAtt.attachPaths[0] === 'docs/arch.png' &&
        dExtractDone.action === 'extract_media' && dExtractDone.doneAfter === true && dExtractDone.extractDir.outputDir === 'out' &&
        dAskBeatsAtt.action === 'stop' && dAskBeatsAtt.reason === 'needs_user_input' &&
        extractedDom.length === 2 && extractedDom[0].kind === 'image' && extractedDom[0].filename === 'hero-1.png' &&
        extractedDom[1].kind === 'svg' && extractedDom[1].filename === 'hero-2.svg' &&
        pillAtt.shortState === 'Attach' && pillExt.shortState === 'Extract' &&
        AC.isPermanentMissingAttachmentError('No files could be prepared for attachment (.tmp-audit/01-home-dark.png: file not found)') === true &&
        AC.isPermanentMissingAttachmentError('vm_1.png: capture not found or invalid') === true &&
        AC.isPermanentMissingAttachmentError('Direct CDP bridge required for local file attachment.') === false &&
        AC.isPermanentMissingAttachmentError('Failed to attach files to composer.') === false,
      JSON.stringify({ attParsed, exDefault, exFile, exDir, dAutoAtt, dAutoAttLoopGuard, dTagAtt, dExtractDone, dAskBeatsAtt, extractedDom: extractedDom.map(x => ({ kind: x.kind, filename: x.filename })) })
    );
  }

  // Preset selection isolation & AI Studio "+ Create new instruction" dropdown robustness
  {
    const contentSrc = fs.readFileSync(path.join(__dirname, 'extensions', 'aistudio-bridge', 'content.js'), 'utf8');
    const pCube = { id: 'local_9002', name: 'alpha-app', folder: 'D:/work/alpha-app', enabled: true, connected: true };
    const pMap = { id: 'local_9001', name: 'beta-map', folder: 'D:/work/beta-map', enabled: true, connected: true };
    const promptOrder1 = P.buildSystemInstructions({ projects: [pMap, pCube] });
    const promptOrder2 = P.buildSystemInstructions({ projects: [pCube, pMap] });
    const onlyCube = P.filterSelectedProjects([pMap], new Set([pCube.id]));
    const powerSrc = fs.readFileSync(path.join(__dirname, 'extensions', 'aistudio-bridge', 'power.js'), 'utf8');
    const cdpCalls = [];
    let scrolledVisible = false;
    let fallbackClicked = false;
    const prevWin = global.window;
    const prevDoc = global.document;
    try {
      global.window = { innerWidth: 1280, innerHeight: 800, outerWidth: 1280, outerHeight: 880, screenX: 0, screenY: 0, devicePixelRatio: 1 };
      const bodyEl = { tagName: 'BODY', contains: () => true };
      const visibleBtn = {
        tagName: 'BUTTON',
        getBoundingClientRect: () => ({ left: 100, top: 100, right: 200, bottom: 140, width: 100, height: 40 }),
        scrollIntoView: () => { scrolledVisible = true; },
        contains: () => false,
        click: () => { fallbackClicked = true; },
      };
      const occludedBtn = {
        tagName: 'BUTTON',
        getBoundingClientRect: () => ({ left: 300, top: 300, right: 400, bottom: 340, width: 100, height: 40 }),
        scrollIntoView: () => {},
        contains: () => false,
        click: () => { fallbackClicked = true; },
      };
      global.document = {
        hidden: false,
        querySelectorAll: () => [],
        elementFromPoint: (x, y) => (x >= 100 && x <= 200 && y >= 100 && y <= 140 ? visibleBtn : bodyEl),
      };
      PWR.setHumanActor(async msg => { cdpCalls.push(msg); return { ok: true }; });
      await PWR.humanClick(visibleBtn);
      const cdpCountAfterVisible = cdpCalls.length;
      await PWR.humanClick(occludedBtn);
      PWR.setHumanActor(null);
      ok(
        'humanClick avoids scrolling visible targets, rejects BODY occlusion, and routes AI Studio clicks through clickAiElement',
        scrolledVisible === false &&
          cdpCountAfterVisible === 1 &&
          cdpCalls.length === 1 &&
          fallbackClicked === true &&
          contentSrc.includes('async function clickAiElement') &&
          powerSrc.includes('findExposedElementPoint') &&
          powerSrc.includes('isInteractiveWrapperFor'),
        JSON.stringify({ scrolledVisible, cdpCountAfterVisible, totalCdp: cdpCalls.length, fallbackClicked })
      );
    } finally {
      global.window = prevWin;
      global.document = prevDoc;
    }

    ok(
      'AI Studio preset selection never falls back to another project and dropdown Create new instruction avoids toggle-close',
      onlyCube.length === 0 &&
        promptOrder1 === promptOrder2 &&
        promptOrder1.includes('"project":"alpha-app"') &&
        !contentSrc.includes('gracefully fall back to all connected') &&
        contentSrc.includes('findCreateNewInstructionEl') &&
        contentSrc.includes('isProfileDropdownOpen') &&
        contentSrc.includes('keepOpenIfMissing'),
      JSON.stringify({ onlyCubeCount: onlyCube.length, equalOrder: promptOrder1 === promptOrder2 })
    );
  }

  // v3.35.2: Gemini Web rate-limit banner detection ("Limit reached · Resets at HH:MM") & French continuation detection
  {
    const now1830 = new Date(2026, 11, 11, 18, 30, 0).getTime();
    const rlAbs = AC.parseRateLimitBanner('Limit reached · Resets at 21:03 See usage Upgrade', now1830);
    const rlPm = AC.parseRateLimitBanner('Limit reached · Resets at 9:03 PM', now1830);
    const rlFrRel = AC.parseRateLimitBanner('Limite atteinte \u00b7 R\u00e9initialisation dans 1 h 30 min', now1830);
    const rlNoTime = AC.parseRateLimitBanner("You've reached your usage limit", now1830);
    const rlNormal = AC.parseRateLimitBanner('Fusion et push termin\u00e9s sur origin/main.', now1830);
    const dWaitRl = AC.classifyTurnState(
      { isGenerating: false, lastTurnText: '\u00c9tape 1 termin\u00e9e, je passe \u00e0 la suite.', rateLimit: rlAbs },
      { previousTexts: [], consecutiveCount: 0, maxConsecutive: 8 }
    );
    const dStopRl = AC.classifyTurnState(
      { isGenerating: false, lastTurnText: '\u00c9tape 1 termin\u00e9e, je passe \u00e0 la suite.', rateLimit: rlNoTime },
      { previousTexts: [], consecutiveCount: 0, maxConsecutive: 8 }
    );
    const dDoneWithRl = AC.classifyTurnState(
      { isGenerating: false, lastTurnText: 'Tout est termin\u00e9. [REBOUND_DONE]', rateLimit: rlAbs },
      { previousTexts: [], consecutiveCount: 0, maxConsecutive: 8 }
    );
    const pillRl = AC.formatPillSummary({
      enabled: true,
      status: 'cooldown',
      delayUntil: now1830 + 3600000,
      delayIsRateLimit: true,
      delayResetLabel: '21:03',
      consecutiveCount: 0,
      maxConsecutive: 8,
    });
    const frPrompt = AC.buildContinuationPrompt(
      { lastTurnText: 'Fusion et push termin\u00e9s sur origin/main.\nR\u00e9capitulatif final : sauvegard\u00e9e et valid\u00e9e.' },
      { promptPreset: 'general' },
      4
    );
    ok(
      'v3.35.2: rate-limit banner pauses until reset time (not transient retry) and French recap triggers French prompt',
      rlAbs && rlAbs.limited === true && rlAbs.resetLabel === '21:03' && rlAbs.waitSeconds > 9000 && rlAbs.waitSeconds < 9300 &&
        rlPm && rlPm.resetLabel === '21:03' &&
        rlFrRel && rlFrRel.waitSeconds === 5415 &&
        rlNoTime && rlNoTime.limited === true && rlNoTime.waitSeconds === 0 &&
        rlNormal === null &&
        AC.isTransientErrorText('Limit reached · Resets at 21:03') === false &&
        AC.isTransientErrorText('Something went wrong') === true &&
        dWaitRl.state === 'rate_limit' && dWaitRl.action === 'wait_rate_limit' && dWaitRl.resetLabel === '21:03' &&
        dStopRl.state === 'rate_limit' && dStopRl.action === 'stop' && dStopRl.reason === 'rate_limit_reached' &&
        dDoneWithRl.state === 'done' && dDoneWithRl.action === 'stop' &&
        pillRl.shortState === 'Limit 21:03' &&
        frPrompt.startsWith('Continue (relance auto #4)'),
      JSON.stringify({ rlAbs, rlPm, rlFrRel, rlNoTime, dWaitRl, dStopRl, dDoneWithRl, pillRl, frPrompt })
    );
  }

  // 42. Voluntary manual stop pauses Auto-Continue (never retries/continues) and resumes on next user message
  {
    const acSrc = fs.readFileSync(path.join(EXT_DIR, 'autocontinue.js'), 'utf8');
    const ctSrc = fs.readFileSync(path.join(EXT_DIR, 'content.js'), 'utf8');
    const stopEn = typeof AC.isManualStopBannerText === 'function' && AC.isManualStopBannerText('You stopped this response');
    const stopFr = typeof AC.isManualStopBannerText === 'function' && AC.isManualStopBannerText('Vous avez arr\u00eat\u00e9 cette r\u00e9ponse');
    const stopShortFr = typeof AC.isManualStopBannerText === 'function' && AC.isManualStopBannerText('R\u00e9ponse arr\u00eat\u00e9e');
    const stopFalseNormal = typeof AC.isManualStopBannerText === 'function' && AC.isManualStopBannerText('I finished editing the file and ran the tests.');
    const stopFalseLong = typeof AC.isManualStopBannerText === 'function' && AC.isManualStopBannerText('Here is a long explanation about how Gemini shows "You stopped this response" in the UI when a user interrupts a long generation. '.repeat(2));
    const notTransient = AC.isTransientErrorText('You stopped this response') === false && AC.isTransientErrorText('Vous avez arr\u00eat\u00e9 cette r\u00e9ponse') === false;
    const dUserStopFlag = AC.classifyTurnState(
      { isGenerating: false, userStopped: true, hasContinueButton: true, hasRetryButton: true, lastTurnText: 'Je passe \u00e0 la suite.' },
      { previousTexts: [], consecutiveCount: 0, maxConsecutive: 8 }
    );
    const dUserStopErr = AC.classifyTurnState(
      { isGenerating: false, errorText: 'You stopped this response', hasRetryButton: true, lastTurnText: 'Step 1 done, continuing...' },
      { previousTexts: [], consecutiveCount: 0, maxConsecutive: 8 }
    );
    const dUserStopTurn = AC.classifyTurnState(
      { isGenerating: false, lastTurnText: 'Vous avez arr\u00eat\u00e9 cette r\u00e9ponse' },
      { previousTexts: [], consecutiveCount: 0, maxConsecutive: 8 }
    );
    const pillPaused = AC.formatPillSummary({
      enabled: false,
      pausedByManualStop: true,
      status: 'paused_manual_stop',
      statusReason: 'Paused: you clicked Stop',
      consecutiveCount: 2,
      maxConsecutive: 8,
    });
    const acHasClickGuard = /pauseAfterManualStop/.test(acSrc) && /findStopButton/.test(acSrc) && /pausedByManualStop/.test(acSrc);
    const ctHasStopGuard = /pausedByManualStop/.test(ctSrc) && /findStopButton/.test(ctSrc);
    ok(
      'manual stop detection pauses Auto-Continue (no retry/continue) and wires auto-resume on next user message',
      stopEn === true && stopFr === true && stopShortFr === true &&
        stopFalseNormal === false && stopFalseLong === false && notTransient &&
        dUserStopFlag.state === 'user_stopped' && dUserStopFlag.action === 'stop' && dUserStopFlag.reason === 'user_stopped_generation' &&
        dUserStopErr.state === 'user_stopped' && dUserStopErr.action === 'stop' &&
        dUserStopTurn.state === 'user_stopped' && dUserStopTurn.action === 'stop' &&
        pillPaused.label === 'Rebound · Auto PAUSE' && pillPaused.shortState === 'Stop' && pillPaused.quickAction === 'ON' &&
        acHasClickGuard && ctHasStopGuard,
      JSON.stringify({ stopEn, stopFr, stopShortFr, stopFalseNormal, stopFalseLong, notTransient, dUserStopFlag, dUserStopErr, dUserStopTurn, pillPaused, acHasClickGuard, ctHasStopGuard })
    );
  }

  // 43. Studio UI: cell span buttons removed and anti-overflow menu wired
  {
    const appJs = fs.readFileSync(path.join(ROOT, 'interface', 'app.js'), 'utf8');
    const appCss = fs.readFileSync(path.join(ROOT, 'interface', 'app.css'), 'utf8');
    const indexHtml = fs.readFileSync(path.join(ROOT, 'interface', 'index.html'), 'utf8');
    const noSpanBtns = !/multi-span-col|multi-span-row|cyclerSpanColMulti|cyclerSpanRowMulti/.test(appJs) &&
      !/multi-span-col|multi-span-row/.test(appCss);
    const hasMoreMenu = /creerMenuOverflow/.test(appJs) && /\.ui-more-wrap/.test(appCss) && /ui-more-wrap/.test(indexHtml);
    ok(
      'Studio UI removes cell span buttons/logic and wires anti-overflow menu',
      noSpanBtns && hasMoreMenu,
      JSON.stringify({ noSpanBtns, hasMoreMenu })
    );
  }

  // 44. Anti-spam guard: never fire during "Connecting to Rebound Mcp/..." and clarify turn-cap vs usage-quota wrap-up
  {
    const acSrc = fs.readFileSync(path.join(EXT_DIR, 'autocontinue.js'), 'utf8');
    const connEn = typeof AC.isMcpConnectingText === 'function' && AC.isMcpConnectingText('Connecting to Rebound Mcp/projets');
    const connFr = typeof AC.isMcpConnectingText === 'function' && AC.isMcpConnectingText('Connexion \u00e0 Rebound Mcp/projets');
    const connNormal = typeof AC.isMcpConnectingText === 'function' && AC.isMcpConnectingText('Le serveur MCP a red\u00e9marr\u00e9, tout est termin\u00e9.');
    const dConn = AC.classifyTurnState(
      { isGenerating: false, lastTurnText: 'Connecting to Rebound Mcp/projets' },
      { previousTexts: [], consecutiveCount: 5, maxConsecutive: 8 }
    );
    const wrapTurnFr = AC.buildContinuationPrompt(
      { lastTurnText: '\u00c9tape 7 termin\u00e9e, je continue.' },
      { maxConsecutive: 8 },
      8
    );
    const wrapCtxFr = AC.buildContinuationPrompt(
      { lastTurnText: '\u00c9tape 2 termin\u00e9e, je continue.', contextPct: 93 },
      { maxConsecutive: 8 },
      2
    );
    const retryTracksHistory = /if \(effectiveDecision\.action === 'send_retry'\)[\s\S]{0,1400}seenTurnKeys\.add\(turnKey\)/.test(acSrc);
    ok(
      'Auto-Continue waits on MCP Connecting turns, tracks send_retry history, and distinguishes turn-cap from quota in wrap-up',
      connEn === true && connFr === true && connNormal === false &&
        dConn.state === 'mcp_connecting' && dConn.action === 'wait' &&
        wrapTurnFr.includes('relances auto 8/8') && !wrapTurnFr.includes('quota 100%') &&
        wrapCtxFr.includes('contexte 93%') &&
        retryTracksHistory,
      JSON.stringify({ connEn, connFr, connNormal, dConn, wrapTurnFr, wrapCtxFr, retryTracksHistory })
    );
  }

  // 45. Human-locked settings guard: AI aistudio_set_settings cannot alter maxConsecutiveTurns/mode/autoWrapUp and never persists to disk
  {
    const ctSrc = fs.readFileSync(path.join(EXT_DIR, 'content.js'), 'utf8');
    const setBlockMatch = ctSrc.match(/if \(tool === 'aistudio_set_settings'\) \{[\s\S]*?\n    \}/);
    const setBlock = setBlockMatch ? setBlockMatch[0] : '';
    const blocksTurns = !/patch\.maxConsecutiveTurns\s*=/.test(setBlock);
    const blocksMode = !/patch\.mode\s*=/.test(setBlock);
    const blocksWrap = !/patch\.autoWrapUpEnabled\s*=/.test(setBlock) && !/patch\.autoWrapUpPct\s*=/.test(setBlock);
    const nonPersistent = /sendBg\(\{\s*type:\s*'SET_SETTINGS',\s*patch,\s*persist:\s*false\s*\}\)/.test(setBlock);
    const bgSrcPersist = fs.readFileSync(path.join(EXT_DIR, 'background.js'), 'utf8');
    const bgHonorsPersist = /if \(msg\.persist !== false\)\s*\{\s*await saveStore\(\{\s*settings:\s*next\s*\}\)/.test(bgSrcPersist);
    const protoTool = (P.AISTUDIO_META_TOOLS || []).find(t => t && t.name === 'aistudio_set_settings');
    const protoProps = (protoTool && protoTool.inputSchema && protoTool.inputSchema.properties) || {};
    const protoExcludesHumanGuards = !('maxConsecutiveTurns' in protoProps) && !('mode' in protoProps) && !('autoWrapUpEnabled' in protoProps) && !('autoWrapUpPct' in protoProps);
    ok(
      'AI aistudio_set_settings blocks human guardrails (maxConsecutiveTurns/mode/autoWrapUp) and uses persist: false',
      Boolean(setBlock) && blocksTurns && blocksMode && blocksWrap && nonPersistent && bgHonorsPersist && protoExcludesHumanGuards,
      JSON.stringify({ hasBlock: Boolean(setBlock), blocksTurns, blocksMode, blocksWrap, nonPersistent, bgHonorsPersist, protoExcludesHumanGuards })
    );
  }

  // 46. Visual stability & screenshot audit fixes: compact session badges, unclipped Undo/Undo all, non-overlapping minimap, stable AI Studio overlay
  {
    const ctSrc = fs.readFileSync(path.join(EXT_DIR, 'content.js'), 'utf8');
    const appJs = fs.readFileSync(path.join(ROOT, 'interface', 'app.js'), 'utf8');
    const appCss = fs.readFileSync(path.join(ROOT, 'interface', 'app.css'), 'utf8');
    const overlayStable = /if \(drawerOpen \|\| wrapHovered\) return;/.test(ctSrc) &&
      /const prevDrawerScrollTop = drawer\.scrollTop;/.test(ctSrc);
    const compactSessBadge = /function badgeSessionCourt\(/.test(appJs) &&
      /\.sess-tag\s*\{[\s\S]{0,400}max-width:/.test(appCss) &&
      /\.ed-tab-sess\s*\{[\s\S]{0,400}max-width:/.test(appCss);
    const chgUnclipped = /\.chg-item-info\s*\{[^}]*flex:\s*1 1 0[^}]*overflow:\s*hidden/.test(appCss) &&
      /\.insp-chg-bar\s*>\s*span\s*\{[^}]*text-overflow:\s*ellipsis/.test(appCss);
    const minimapNonOverlapping = /\.studio-map\s*\{[\s\S]{0,400}position:\s*relative;/.test(appCss);
    ok(
      'Studio UI fixes compact session badges, Undo clipping, minimap/timeline overlap, and AI Studio overlay stability',
      overlayStable && compactSessBadge && chgUnclipped && minimapNonOverlapping,
      JSON.stringify({ overlayStable, compactSessBadge, chgUnclipped, minimapNonOverlapping })
    );
  }

  // 47. AI Studio Playground full controls: Long Decode (1048576), searchSource, safetySettings, Edit JSON schema, turn edit/delete/append, topbar actions & surfaces
  {
    const cfgTool = (P.AISTUDIO_META_TOOLS || []).find(t => t && t.name === 'aistudio_configure');
    const cfgProps = (cfgTool && cfgTool.inputSchema && cfgTool.inputSchema.properties) || {};
    const uiTool = (P.AISTUDIO_META_TOOLS || []).find(t => t && t.name === 'aistudio_ui_action');
    const uiActions = (uiTool && uiTool.inputSchema && uiTool.inputSchema.properties && uiTool.inputSchema.properties.action && uiTool.inputSchema.properties.action.enum) || [];
    const uiSurfaces = (uiTool && uiTool.inputSchema && uiTool.inputSchema.properties && uiTool.inputSchema.properties.surface && uiTool.inputSchema.properties.surface.enum) || [];

    const hasSchemaProps = 'searchSource' in cfgProps && 'safetySettings' in cfgProps;
    const hasActions = ['append_turn', 'delete_turn', 'edit_turn', 'reset_settings', 'get_code', 'make_app', 'set_title', 'attach_youtube', 'open_tools_menu']
      .every(a => uiActions.includes(a));
    const hasSurfaces = ['history', 'my_apps', 'gallery', 'dashboard'].every(s => uiSurfaces.includes(s));

    // Behavioral check on Long Decode clamping: 'long_decode' -> 1048576 while 'max' defaults to 65536 when rawMax is absent
    const ldRes = PWR.clampSettingValue('long_decode', 1, 0, 65536);
    const ldBounded = PWR.clampSettingValue('long_decode', 1, 1048576, 65536);
    const numLongDecode = PWR.clampSettingValue(200000, 1, 1048576, 65536);

    // Behavioral check on Edit JSON schema aria-label matching without "structured" text on the button itself
    let editSchemaClicked = false;
    let savedSchemaVal = '';
    const prevDoc = global.document;
    const prevWin = global.window;
    const mkEl = (tag, opts = {}) => ({
      tagName: tag.toUpperCase(),
      isConnected: true,
      disabled: false,
      value: opts.value || '',
      textContent: opts.text || '',
      attrs: opts.attrs || {},
      getAttribute(k) { return this.attrs[k] ?? null; },
      setAttribute(k, v) { this.attrs[k] = String(v); },
      getBoundingClientRect: () => ({ left: 10, top: 10, width: 80, height: 28 }),
      getClientRects: () => [{ left: 10, top: 10, width: 80, height: 28 }],
      closest: () => null,
      querySelector: () => null,
      querySelectorAll: () => [],
      dispatchEvent: () => true,
      click() { if (opts.onClick) opts.onClick(this); },
    });
    const fakeEditBtn = mkEl('button', {
      text: 'Edit',
      attrs: { 'aria-label': 'Edit JSON schema' },
      onClick() { editSchemaClicked = true; },
    });
    const fakeTextarea = mkEl('textarea', {});
    const fakeSaveBtn = mkEl('button', {
      text: 'Save',
      onClick() { savedSchemaVal = fakeTextarea.value; },
    });
    const fakeToggle = mkEl('button', {
      attrs: { role: 'switch', 'aria-label': 'Structured outputs', 'aria-checked': 'true' },
    });
    const fakeDoc = {
      hidden: false,
      querySelector(sel) {
        if (sel.includes('textarea')) return fakeTextarea;
        return null;
      },
      querySelectorAll(sel) {
        if (sel.includes('mat-slide-toggle') || sel.includes('switch')) return [fakeToggle];
        if (sel.includes('mat-dialog-container')) return [fakeSaveBtn];
        if (sel.includes('button')) return [fakeEditBtn];
        return [];
      },
    };
    global.document = fakeDoc;
    global.window = { innerWidth: 1280, innerHeight: 800 };
    const schemaRes = await PWR.setStructuredOutputSchemaDom(fakeDoc, { type: 'object', properties: { ok: { type: 'boolean' } } });
    if (prevDoc === undefined) delete global.document; else global.document = prevDoc;
    if (prevWin === undefined) delete global.window; else global.window = prevWin;

    const hasPowerHelpers = typeof PWR.setSafetySettingsDom === 'function' &&
      typeof PWR.deleteTurnDom === 'function' &&
      typeof PWR.editTurnDom === 'function' &&
      typeof PWR.getCodeSnippetDom === 'function' &&
      typeof PWR.setPromptTitleDom === 'function' &&
      typeof PWR.attachYoutubeUrlDom === 'function';

    const ctSrc = fs.readFileSync(path.join(EXT_DIR, 'content.js'), 'utf8');
    const contentHandles = ctSrc.includes("act === 'append_turn'") &&
      ctSrc.includes("act === 'delete_turn'") &&
      ctSrc.includes("act === 'edit_turn'");

    ok(
      'AI Studio Playground exposes full controls (Long Decode 1M, searchSource, safetySettings, Edit JSON schema, append/edit/delete turn, get_code, make_app, reset_settings, set_title, attach_youtube, surfaces)',
      hasSchemaProps && hasActions && hasSurfaces &&
        ldRes.value === 1048576 && ldBounded.value === 1048576 && numLongDecode.value === 200000 &&
        schemaRes && schemaRes.ok === true && editSchemaClicked && savedSchemaVal.includes('"ok"') &&
        hasPowerHelpers && contentHandles,
      JSON.stringify({ hasSchemaProps, hasActions, hasSurfaces, ldRes, ldBounded, numLongDecode, schemaRes, editSchemaClicked, savedLen: savedSchemaVal.length, hasPowerHelpers, contentHandles })
    );
  }

  // 48. Gemini Web Auto-Continue anti-duplicate-send, user attachment guard, Stop/Send isolation, pending user turn & cross-world takeover
  {
    const gemini = AC.getAdapterForHost('gemini.google.com');
    const acSrc = fs.readFileSync(path.join(EXT_DIR, 'autocontinue.js'), 'utf8');

    // 48a. classifyTurnState must wait on pendingUserTurn and on unsent user composer attachment (never hijack or double-send #1)
    const dPendingUser = AC.classifyTurnState(
      { isGenerating: false, pendingUserTurn: true, lastTurnText: '\u00c9tape 1 termin\u00e9e, je continue.' },
      { previousTexts: [], consecutiveCount: 0, maxConsecutive: 8 }
    );
    const dPendingUserWithStaleErr = AC.classifyTurnState(
      { isGenerating: false, pendingUserTurn: true, errorText: 'Something went wrong', lastTurnText: '\u00c9tape 1 termin\u00e9e.' },
      { previousTexts: [], consecutiveCount: 0, maxConsecutive: 8 }
    );
    const dUserAttach = AC.classifyTurnState(
      { isGenerating: false, hasUserAttachment: true, lastTurnText: '\u00c9tape 1 termin\u00e9e, je continue.' },
      { previousTexts: [], consecutiveCount: 0, maxConsecutive: 8 }
    );
    const dUserAttachDone = AC.classifyTurnState(
      { isGenerating: false, hasUserAttachment: true, lastTurnText: 'Tout est termin\u00e9. [REBOUND_DONE]' },
      { previousTexts: [], consecutiveCount: 0, maxConsecutive: 8 }
    );

    // 48b. DOM behavioral tests for hasComposerAttachment, findStopButton/findSendButton isolation, and submitPrompt anti-double-send
    const prevDoc = global.document;
    const prevWin = global.window;
    const prevEvent = global.Event;
    const prevInputEvent = global.InputEvent;
    const prevKeyboardEvent = global.KeyboardEvent;
    try {
      global.Event = class FakeEvent { constructor(t, o) { this.type = t; Object.assign(this, o); } };
      global.InputEvent = class FakeInputEvent extends global.Event {};
      global.KeyboardEvent = class FakeKeyboardEvent extends global.Event {};
      global.window = { innerWidth: 1280, innerHeight: 800 };

      const mkNode = (tag, opts = {}) => {
        const node = {
          tagName: tag.toUpperCase(),
          isConnected: true,
          disabled: Boolean(opts.disabled),
          isContentEditable: Boolean(opts.editable),
          className: opts.className || '',
          textContent: opts.text || '',
          innerText: opts.text || '',
          src: opts.src || '',
          attrs: Object.assign({}, opts.attrs || {}),
          children: opts.children || [],
          parentElement: opts.parent || null,
          classList: {
            contains: c => String(node.className || '').split(/\s+/).includes(c),
          },
          getAttribute(k) { return Object.prototype.hasOwnProperty.call(this.attrs, k) ? this.attrs[k] : null; },
          setAttribute(k, v) { this.attrs[k] = String(v); },
          getBoundingClientRect: () => ({ left: 10, top: 10, width: 80, height: 32 }),
          getClientRects: () => [{ left: 10, top: 10, width: 80, height: 32 }],
          closest(sel) {
            let cur = this;
            while (cur) {
              if (cur._matches && cur._matches(sel)) return cur;
              cur = cur.parentElement;
            }
            return null;
          },
          querySelector(sel) { return (this.querySelectorAll(sel) || [])[0] || null; },
          querySelectorAll(sel) { return opts.qsa ? opts.qsa(sel, this) : []; },
          cloneNode() { return { querySelectorAll: () => [], textContent: this.textContent }; },
          replaceChildren() { this.textContent = ''; this.innerText = ''; },
          appendChild(ch) {
            this.textContent = (this.textContent ? this.textContent + '\n' : '') + (ch.textContent || '');
            this.innerText = this.textContent;
          },
          focus() {},
          dispatchEvent(ev) {
            if (opts.onDispatch) opts.onDispatch(ev);
            return true;
          },
          click() { if (opts.onClick) opts.onClick(this); },
          _matches: opts.matches || (() => false),
        };
        return node;
      };

      // Case 1: Composer has a user-pasted image preview -> hasComposerAttachment === true and submitPrompt refuses without allowAttachments
      const blobImg = mkNode('img', { src: 'blob:https://gemini.google.com/abc-123' });
      const composerAreaWithImg = mkNode('div', {
        className: 'input-area-container',
        matches: sel => sel.includes('input-area-container'),
        qsa: sel => (sel.includes('img[src^="blob:"]') ? [blobImg] : []),
      });
      let sendClickedWithAttach = 0;
      const sendBtnAttach = mkNode('button', {
        className: 'send-button',
        attrs: { 'aria-label': 'Send message' },
        parent: composerAreaWithImg,
        onClick: () => { sendClickedWithAttach += 1; },
      });
      const composerWithImg = mkNode('div', {
        editable: true,
        className: 'ql-editor',
        attrs: { contenteditable: 'true', role: 'textbox' },
        parent: composerAreaWithImg,
      });
      const docWithAttach = {
        hidden: false,
        createElement: tag => mkNode(tag),
        querySelectorAll(sel) {
          if (sel.includes('.ql-editor')) return [composerWithImg];
          if (sel.includes('button.send-button')) return [sendBtnAttach];
          return [];
        },
      };
      global.document = docWithAttach;
      const detectedAttach = typeof gemini.hasComposerAttachment === 'function' && gemini.hasComposerAttachment(docWithAttach);
      const blockedSubmit = await gemini.submitPrompt(docWithAttach, 'Continue (relance auto #1)', { allowNonEmpty: true });

      // Case 1b: Permanent "+" add-attachment button, empty Angular file-preview shells (600x0 or empty 600x24),
      // stale <input type="file"> from a previous turn, and inline SVG/tiny icons must NOT trigger Draft false positives
      const addAttachBtn = mkNode('button', {
        className: 'upload-card-button',
        attrs: { 'data-test-id': 'add-attachment-button', 'aria-label': 'Add files' },
      });
      const collapsedPreview = mkNode('uploader-file-preview', { className: 'file-preview-container', text: '' });
      collapsedPreview.getBoundingClientRect = () => ({ left: 10, top: 10, width: 600, height: 0 });
      const emptyBoxPreview = mkNode('div', { className: 'file-preview-wrapper', text: '   ' });
      emptyBoxPreview.getBoundingClientRect = () => ({ left: 10, top: 10, width: 600, height: 24 });
      const staleFileInput = mkNode('input', { attrs: { type: 'file' } });
      staleFileInput.files = [{ name: 'already-sent.png' }];
      const svgIconImg = mkNode('img', { src: 'data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=' });
      const tinyIconImg = mkNode('img', { src: 'data:image/png;base64,AAAA' });
      tinyIconImg.getBoundingClientRect = () => ({ left: 10, top: 10, width: 16, height: 16 });
      const composerAreaAddBtnOnly = mkNode('div', {
        className: 'input-area-container',
        matches: sel => sel.includes('input-area-container'),
        qsa: sel => {
          if (sel.includes('[data-test-id*="attachment" i]')) return [addAttachBtn];
          if (sel === 'uploader-file-preview') return [collapsedPreview];
          if (sel === '[class*="file-preview"]') return [collapsedPreview, emptyBoxPreview];
          if (sel === 'input[type="file"]') return [staleFileInput];
          if (sel === 'img[src^="data:image/"]') return [svgIconImg, tinyIconImg];
          return [];
        },
      });
      const composerAddBtnOnly = mkNode('div', {
        editable: true,
        className: 'ql-editor',
        attrs: { contenteditable: 'true', role: 'textbox' },
        parent: composerAreaAddBtnOnly,
      });
      const docAddBtnOnly = {
        hidden: false,
        querySelectorAll: sel => (sel.includes('.ql-editor') ? [composerAddBtnOnly] : []),
      };
      const noFalseAttach = gemini.hasComposerAttachment(docAddBtnOnly) === false;
      const pillDraft = AC.formatPillSummary({ enabled: true, status: 'composer_attachment', consecutiveCount: 0, maxConsecutive: 8 });

      // Case 2: Slow submit where sendBtn.click() adds a new user-query (and disables sendBtn) while composer text stays non-empty -> NO Enter/CDP fallback double-submit!
      let clickCount = 0;
      let enterDispatches = 0;
      let cdpEnterCalls = 0;
      const userTurns = [mkNode('user-query', { text: 'Initial prompt' })];
      const composerAreaClean = mkNode('div', {
        className: 'input-area-container',
        matches: sel => sel.includes('input-area-container'),
        qsa: () => [],
      });
      const composerSlow = mkNode('div', {
        editable: true,
        className: 'ql-editor',
        attrs: { contenteditable: 'true', role: 'textbox' },
        parent: composerAreaClean,
        onDispatch: ev => { if (ev && ev.type === 'keydown' && ev.key === 'Enter') enterDispatches += 1; },
      });
      const sendBtnSlow = mkNode('button', {
        className: 'send-button',
        attrs: { 'aria-label': 'Send message' },
        parent: composerAreaClean,
        onClick(btn) {
          clickCount += 1;
          btn.disabled = true;
          // Simulate slow Gemini UI: user turn appears after 120ms while .ql-editor still hasn't cleared yet
          setTimeout(() => {
            userTurns.push(mkNode('user-query', { text: 'Continue (relance auto #1)' }));
          }, 120);
        },
      });
      global.window.__reboundCdpSend = async msg => {
        if (msg && msg.type === 'CDP_DISPATCH_ENTER') cdpEnterCalls += 1;
        return { ok: true };
      };
      const docSlow = {
        hidden: false,
        createElement: tag => mkNode(tag),
        querySelectorAll(sel) {
          if (sel.includes('.ql-editor')) return [composerSlow];
          if (sel.includes('button.send-button')) return sendBtnSlow.disabled ? [] : [sendBtnSlow];
          if (sel.includes('user-query')) return userTurns;
          return [];
        },
      };
      global.document = docSlow;
      const slowSubmitRes = await gemini.submitPrompt(docSlow, 'Continue (relance auto #1)', { allowNonEmpty: true });

      // Case 3: Stop button with bare aria-label="Stop" or .stop-icon is recognized as Stop and NEVER returned by findSendButton
      const stopIconChild = mkNode('div', { className: 'stop-icon' });
      const bareStopBtn = mkNode('button', {
        className: 'send-button stop',
        attrs: { 'aria-label': 'Stop' },
        qsa: sel => (sel.includes('stop-icon') ? [stopIconChild] : []),
      });
      const docBareStop = {
        hidden: false,
        querySelectorAll(sel) {
          if (sel.includes('aria-label="Stop"') || sel.includes('.send-button.stop') || sel.includes('button.send-button')) return [bareStopBtn];
          return [];
        },
      };
      const foundBareStop = gemini.findStopButton(docBareStop) === bareStopBtn;
      const sendRejectedStop = gemini.findSendButton(docBareStop) === null;

      // Case 4: Cross-world takeover reads dataset.reboundAcOwner (immune to null CustomEvent.detail) & upgrades ISOLATED -> CDP
      const crossWorldFixed = /docRoot\.dataset\.reboundAcOwner\s*=\s*instanceId[\s\S]{0,400}rebound-autocontinue-takeover/.test(acSrc) &&
        /reboundAcHasCdp/.test(acSrc) &&
        /onTakeover[\s\S]{0,260}reboundAcOwner/.test(acSrc);

      ok(
        'Gemini Web Auto-Continue blocks hijacking user attachments, prevents submitPrompt double-sends, waits on unanswered user turns, isolates Stop/Send, and fixes cross-world takeover',
        dPendingUser.state === 'awaiting_response' && dPendingUser.action === 'wait' &&
          dPendingUserWithStaleErr.state === 'awaiting_response' && dPendingUserWithStaleErr.action === 'wait' &&
          dUserAttach.state === 'composer_attachment' && dUserAttach.action === 'wait' &&
          dUserAttachDone.state === 'done' && dUserAttachDone.action === 'stop' &&
          detectedAttach === true &&
          noFalseAttach === true &&
          pillDraft.shortState === 'Draft' &&
          blockedSubmit && blockedSubmit.ok === false && blockedSubmit.hasUserAttachment === true && sendClickedWithAttach === 0 &&
          slowSubmitRes && slowSubmitRes.ok === true && clickCount === 1 && enterDispatches === 0 && cdpEnterCalls === 0 &&
          foundBareStop === true && sendRejectedStop === true &&
          crossWorldFixed === true,
        JSON.stringify({
          dPendingUser,
          dPendingUserWithStaleErr,
          dUserAttach,
          dUserAttachDone,
          detectedAttach,
          blockedSubmit,
          sendClickedWithAttach,
          slowSubmitRes,
          clickCount,
          enterDispatches,
          cdpEnterCalls,
          foundBareStop,
          sendRejectedStop,
          crossWorldFixed,
        })
      );
    } finally {
      if (prevDoc === undefined) delete global.document; else global.document = prevDoc;
      if (prevWin === undefined) delete global.window; else global.window = prevWin;
      if (prevEvent === undefined) delete global.Event; else global.Event = prevEvent;
      if (prevInputEvent === undefined) delete global.InputEvent; else global.InputEvent = prevInputEvent;
      if (prevKeyboardEvent === undefined) delete global.KeyboardEvent; else global.KeyboardEvent = prevKeyboardEvent;
    }
  }

  // 49. Studio UI anti-layout-shift: topbar compaction hysteresis, absolute notification dots, fixed icon spinner & non-jumping hunk buttons
  {
    const appJs = fs.readFileSync(path.join(ROOT, 'interface', 'app.js'), 'utf8');
    const appCss = fs.readFileSync(path.join(ROOT, 'interface', 'app.css'), 'utf8');
    const indexHtml = fs.readFileSync(path.join(ROOT, 'interface', 'index.html'), 'utf8');
    const topbarHysteresis = /lastTopbarCompactLevel/.test(appJs) && /uncompactMargin/.test(appJs) && /agentsHiddenPad/.test(appJs);
    const absoluteDots = /\.seance-btn-dot\s*\{[\s\S]{0,160}position:\s*absolute;/.test(appCss) &&
      /\.multi-alert-dot\s*\{[\s\S]{0,160}position:\s*absolute;/.test(appCss) &&
      /button\.mini-ico\.en-cours\s*\{[\s\S]{0,120}padding-left:\s*0;/.test(appCss);
    const stableHunks = !/id="ed-prev-hunk"[^>]*\bhidden\b/.test(indexHtml) &&
      !/id="ed-next-hunk"[^>]*\bhidden\b/.test(indexHtml) &&
      !/\$\('#ed-prev-hunk'\)\.hidden\s*=/.test(appJs) &&
      !/refs\.bPrevHunk\.hidden\s*=/.test(appJs);
    ok(
      'Studio UI eliminates button layout shifts (topbar hysteresis, absolute status dots, centered icon spinner, stable hunk buttons)',
      topbarHysteresis && absoluteDots && stableHunks,
      JSON.stringify({ topbarHysteresis, absoluteDots, stableHunks })
    );

    // 50. Studio Multi hides solo plan pill & avoids button.en-cours spinner/pointer-events collision
    const multiHidesSoloPlanJs = /const hasPlan = !vueMultiActive && Boolean\(plan && plan\.hasPlan/.test(appJs) &&
      /if \(vueMultiActive\)[\s\S]{0,220}majPlanStudio\(null\);/.test(appJs);
    const multiHidesSoloPlanCss = /\.zone-studio\.vue-multi \.studio-topbar \.live-plan-wrap\s*\{\s*display:\s*none;\s*\}/.test(appCss);
    const planActiveNoSpinner = /const hasLiveCalls = Boolean\(dernierMcp && Array\.isArray\(dernierMcp\.enCours\) && dernierMcp\.enCours\.length > 0\);/.test(appJs) &&
      /pill\.classList\.toggle\('plan-actif', inProg && !complete && hasLiveCalls\);/.test(appJs) &&
      !/pill\.classList\.toggle\('en-cours'/.test(appJs) &&
      /\.live-plan-pill\.plan-actif\s*\{/.test(appCss) &&
      !/\.live-plan-pill\.en-cours\s*\{/.test(appCss);
    ok(
      'Studio Multi hides solo plan pill and avoids button.en-cours spinner/pointer-events lock on idle plans',
      multiHidesSoloPlanJs && multiHidesSoloPlanCss && planActiveNoSpinner,
      JSON.stringify({ multiHidesSoloPlanJs, multiHidesSoloPlanCss, planActiveNoSpinner })
    );

    // 51. AI Studio turn-limit wrap-up parity with other sites (configured 25/50/... cap)
    const contentJs51 = fs.readFileSync(path.join(ROOT, 'extensions', 'aistudio-bridge', 'content.js'), 'utf8');
    const turnNotice50 = P.buildTurnLimitWrapUpNotice(50, 50);
    const turnQuotaNotice = P.buildSessionQuotaWrapUpNotice(92, 90, 'turns_23_of_25');
    const ctxQuotaNotice = P.buildSessionQuotaWrapUpNotice(92, 90, 'context_92pct');
    const hasAutoTurnWrap = /turnLimitHit\s*&&[\s\S]{0,180}!turnLimitWrapUpSent[\s\S]{0,240}buildTurnLimitWrapUpNotice\(consecutiveAutoTurns,\s*maxTurns(?:\s*,[^)]*)?\)[\s\S]{0,200}submitPromptToAiStudio\(wrapNotice,\s*\[\]\)/.test(contentJs51);
    const hasNativeFcNotice = /payloadObj\.rebound_notice\s*=\s*activeWrapNotice/.test(contentJs51);
    const hasStateTurnOffset = /getLiveAiStudioStateMeta\(1\)/.test(contentJs51);
    const resetsWrapOnUserTurn = /consecutiveAutoTurns\s*=\s*0;\s*sessionWrapUpSent\s*=\s*false;\s*turnLimitWrapUpSent\s*=\s*false;/.test(contentJs51);
    ok(
      'AI Studio auto-sends next-session wrap-up notice on configured Rebound MCP turn limit (including Native FC and turns_X_of_Y phrasing)',
      turnNotice50.includes('TURN LIMIT REACHED (50/50)') &&
        turnNotice50.includes('Rebound MCP turn limit') &&
        turnNotice50.includes('[REBOUND_DONE]') &&
        turnQuotaNotice.includes('TURN LIMIT WRAP-UP (23/25') &&
        !turnQuotaNotice.includes('context saturation') &&
        ctxQuotaNotice.includes('SESSION QUOTA WRAP-UP (92% >= 90%') &&
        hasAutoTurnWrap &&
        hasNativeFcNotice &&
        hasStateTurnOffset &&
        resetsWrapOnUserTurn,
      JSON.stringify({ hasAutoTurnWrap, hasNativeFcNotice, hasStateTurnOffset, resetsWrapOnUserTurn, turnQuotaNotice: turnQuotaNotice.slice(0, 120) })
    );

    // 114. Every automatic closing message asks for the lessons of the session, once, before the final [REBOUND_DONE]
    const closeFr = 'Prochaine \u00e9tape : v\u00e9rification des fichiers.';
    const closings = {
      turnCap: P.buildTurnLimitWrapUpNotice(50, 50),
      turnQuota: P.buildSessionQuotaWrapUpNotice(92, 90, 'turns_23_of_25'),
      contextQuota: P.buildSessionQuotaWrapUpNotice(92, 90, 'context_92pct'),
    };
    for (const [lang, lastTurnText] of [['en', 'Step 8 complete.'], ['fr', closeFr]]) {
      closings['turns_' + lang] = AC.buildContinuationPrompt({ lastTurnText }, { maxConsecutive: 10 }, 9);
      closings['context_' + lang] = AC.buildContinuationPrompt({ lastTurnText, contextPct: 95 }, { maxConsecutive: 0 }, 2);
      closings['gemini_' + lang] = AC.buildContinuationPrompt({ lastTurnText, usageQuota: { pct: 93, source: 'gemini_5h' } }, { maxConsecutive: 0 }, 2);
      closings['claude_' + lang] = AC.buildContinuationPrompt({ lastTurnText, usageQuota: { pct: 93, source: 'claude_banner' } }, { maxConsecutive: 0 }, 2);
    }
    const lessonAsk = /(?:what this session learned|ce que cette session a appris)/g;
    const closingsWithoutLessons = Object.entries(closings)
      .filter(([, m]) => (m.match(lessonAsk) || []).length !== 1 || m.search(lessonAsk) > m.lastIndexOf('[REBOUND_DONE]') || !/`learn`/.test(m))
      .map(([k, m]) => k + ': ' + m.slice(0, 60));
    ok(
      'every automatic closing (turn cap, turns, context, Gemini, Claude; EN/FR) asks for the session lessons before [REBOUND_DONE]',
      closingsWithoutLessons.length === 0 && !AC.buildContinuationPrompt({ lastTurnText: 'Step 2 complete.' }, { maxConsecutive: 10 }, 5).match(lessonAsk),
      JSON.stringify(closingsWithoutLessons)
    );

    // 52. A2 Studio Solo/Multi shared editor helpers (single source of truth for stats, diff lines, and code lines)
    const hasSharedA2 = /function appliquerStatsDiffEl\(/.test(appJs) &&
      /function construireLigneDiffEl\(/.test(appJs) &&
      /function construireFragmentCodeLignes\(/.test(appJs) &&
      /const ligneCode = \(o, ext\) => construireLigneDiffEl\(o, ext, false\);/.test(appJs) &&
      /appliquerStatsDiffEl\(refs\.edStats,\s*info\.plus,\s*info\.moins,\s*false\);/.test(appJs) &&
      /const d = construireLigneDiffEl\(o,\s*ext,\s*true\);/.test(appJs) &&
      (appJs.match(/construireFragmentCodeLignes\(/g) || []).length >= 5;
    ok(
      'Studio Solo and Multi share unified editor helpers (stats, diff lines, code line fragments)',
      hasSharedA2,
      JSON.stringify({ hasSharedA2 })
    );

    // 53. Option A Step 2: Rust-precomputed intra-line diff short-circuit + Multi SSE/aggregated sync
    const hasRustIntraShortcut = /function htmlLigneDiff\(o, ext, type\)/.test(appJs) &&
      /if \(o && o\.hm !== undefined\) return o\.hm;/.test(appJs) &&
      /_intraDone:\s*Boolean\(e\.intra\)/.test(appJs);
    const hasMultiSseAndSync = /function syncFluxMultiSSE\(/.test(appJs) &&
      /new EventSource\('\.\/api\/events\?' \+ qs\.toString\(\)\)/.test(appJs) &&
      /qs\.set\('scope', 'multi'\)/.test(appJs) &&
      /api\('multi-sync\?' \+ construireQueryMulti\(mode\)\)/.test(appJs) &&
      /if \(!multiSseActif\)/.test(appJs);
    ok(
      'Option A Step 2: Rust pre-rendered intra-line diff shortcut and Multi SSE/aggregated sync wired',
      hasRustIntraShortcut && hasMultiSseAndSync,
      JSON.stringify({ hasRustIntraShortcut, hasMultiSseAndSync })
    );

    // 54. Option A Step 3: Lazy-loaded native ES module for Integrate tab (zero bundler)
    const modIntPath = path.join(ROOT, 'interface', 'modules', 'integrate.js');
    const modIntSrc = fs.existsSync(modIntPath) ? fs.readFileSync(modIntPath, 'utf8') : '';
    const hasLazyIntegrate = /import\('\.\/modules\/integrate\.js'\)/.test(appJs) &&
      /export async function rendrePanneauIntegrer\(ctx\)/.test(modIntSrc);
    ok(
      'Option A Step 3: Integrate tab extracted into lazy-loaded native ES module (interface/modules/integrate.js)',
      hasLazyIntegrate,
      JSON.stringify({ hasLazyIntegrate, modLen: modIntSrc.length })
    );

    // 55. Gemini Web Draft priority over MCP Busy + outer findComposerZone + Studio Multi active filter fixes
    {
      const busyGt = { connectedServers: 1, runningJobs: 1, activeCalls: 0, pendingAccessCount: 0, hasPlan: false };
      const stAttachOverBusy = AC.classifyTurnState(
        { isGenerating: false, hasUserAttachment: true, lastTurnText: 'Step 1 done, continuing to the next step.', groundTruth: busyGt },
        { consecutiveCount: 1, maxConsecutive: 8 }
      );
      const stDraftOverBusy = AC.classifyTurnState(
        { isGenerating: false, hasUserDraft: true, lastTurnText: 'Step 1 done, continuing to the next step.', groundTruth: busyGt },
        { consecutiveCount: 1, maxConsecutive: 8 }
      );
      const stTypingDraft = AC.classifyTurnState(
        { isGenerating: false, hasUserDraft: true, isTypingDraft: true, lastTurnText: 'Step 1 done, continuing to the next step.' },
        { consecutiveCount: 1, maxConsecutive: 8 }
      );
      const pillDraftText = AC.formatPillSummary({ enabled: true, status: 'composer_draft', consecutiveCount: 1, maxConsecutive: 8 });
      const gemini = AC.getAdapterForHost('gemini.google.com');
      const prevDoc55 = global.document;
      const prevWin55 = global.window;
      global.window = { innerWidth: 1280, innerHeight: 800, getComputedStyle: () => ({ display: 'block', visibility: 'visible', opacity: '1' }) };
      const mkSimple = (tag, opts = {}) => ({
        tagName: tag.toUpperCase(),
        isConnected: true,
        className: opts.className || '',
        textContent: opts.text || '',
        parentElement: opts.parent || null,
        getAttribute: k => (opts.attrs && k in opts.attrs ? opts.attrs[k] : null),
        getBoundingClientRect: () => ({ left: 10, top: 10, width: opts.w ?? 120, height: opts.h ?? 36 }),
        closest(sel) {
          let cur = this;
          while (cur) {
            if (cur._matches && cur._matches(sel)) return cur;
            cur = cur.parentElement;
          }
          return null;
        },
        querySelectorAll: sel => (opts.qsa ? opts.qsa(sel) : []),
      });
      const chipRemoveBtn = mkSimple('button', { attrs: { 'aria-label': 'Supprimer' }, w: 20, h: 20 });
      const siblingChip = mkSimple('div', {
        className: 'file-chip-item',
        text: 'capture.png',
        w: 140,
        h: 36,
        qsa: sel => (sel === 'button' ? [chipRemoveBtn] : []),
      });
      const outerInputContainer = mkSimple('input-container', {
        className: 'input-area-container',
        matches: sel => sel.includes('input-container') || sel.includes('input-area-container'),
        qsa: sel => (sel === '[class*="file-chip"]' ? [siblingChip] : []),
      });
      const innerInputArea = mkSimple('div', {
        className: 'input-area',
        parent: outerInputContainer,
        matches: sel => sel.includes('.input-area') && !sel.includes('input-area-container'),
        qsa: () => [],
      });
      const nestedEditor = mkSimple('div', {
        className: 'ql-editor',
        parent: innerInputArea,
        attrs: { contenteditable: 'true', role: 'textbox' },
      });
      const docNested = {
        hidden: false,
        querySelectorAll: sel => (sel.includes('.ql-editor') ? [nestedEditor] : []),
      };
      global.document = docNested;
      const resolvedZone = gemini.findComposerZone(docNested);
      const detectedSiblingChip = gemini.hasComposerAttachment(docNested) === true;
      global.document = prevDoc55;
      global.window = prevWin55;
      ok(
        'Gemini Web Draft (attachment & text) takes priority over MCP Busy and scans outer input-container zone',
        stAttachOverBusy.state === 'composer_attachment' &&
          stAttachOverBusy.action === 'wait' &&
          stDraftOverBusy.state === 'composer_draft' &&
          stDraftOverBusy.action === 'wait' &&
          stTypingDraft.state === 'composer_draft' &&
          stTypingDraft.action === 'wait' &&
          pillDraftText.shortState === 'Draft' &&
          resolvedZone === outerInputContainer &&
          detectedSiblingChip,
        JSON.stringify({
          stAttachOverBusy: stAttachOverBusy.state,
          stDraftOverBusy: stDraftOverBusy.state,
          stTypingDraft: stTypingDraft.state,
          pillDraft: pillDraftText.shortState,
          zoneOuter: resolvedZone === outerInputContainer,
          detectedSiblingChip,
        })
      );
    }

    // 56. AI Studio preset idempotency (2026 Angular/CDK DOM: dialog inside .cdk-overlay-pane, mat-icon ligatures, aria-haspopup="menu", async menu open, repeated & concurrent injections)
    {
      const contentSrc56 = fs.readFileSync(path.join(EXT_DIR, 'content.js'), 'utf8');
      const hasHelpers =
        typeof P.normalizeInstructionName === 'function' &&
        typeof P.extractCleanElementLabel === 'function' &&
        typeof P.itemMatchesCandidateName === 'function' &&
        typeof P.findProfileSelector === 'function' &&
        typeof P.findInstructionMenuItems === 'function' &&
        typeof P.isProfileDropdownOpen === 'function' &&
        typeof P.readCurrentInstructionProfileName === 'function' &&
        typeof P.resolvePresetInjectionDecision === 'function';

      let behavioralOk = false;
      let diag = { hasHelpers };
      if (hasHelpers) {
        // Build a lightweight realistic Angular/CDK DOM tree
        const mkEl = (tag, opts = {}) => {
          const el = {
            tagName: tag.toUpperCase(),
            className: opts.className || '',
            attrs: Object.assign({}, opts.attrs || {}),
            children: [],
            parentElement: null,
            isConnected: true,
            disabled: Boolean(opts.disabled),
            readOnly: Boolean(opts.readOnly),
            value: opts.value || '',
            _text: opts.text || '',
            _visible: opts.visible !== false,
            getAttribute(k) { return k in this.attrs ? this.attrs[k] : null; },
            setAttribute(k, v) { this.attrs[k] = String(v); },
            getBoundingClientRect() { return this._visible ? { left: 10, top: 10, width: 160, height: 34 } : { left: 0, top: 0, width: 0, height: 0 }; },
            get innerText() {
              if (this.children.length) return this.children.map(c => c.innerText).filter(Boolean).join('\n');
              return this._text;
            },
            get textContent() {
              if (this.children.length) return this.children.map(c => c.textContent).filter(Boolean).join(' ');
              return this._text;
            },
            append(...kids) {
              for (const k of kids) { k.parentElement = this; this.children.push(k); }
              return this;
            },
            contains(other) {
              let cur = other;
              while (cur) { if (cur === this) return true; cur = cur.parentElement; }
              return false;
            },
            matches(sel) {
              return sel.split(',').some(part => {
                const s = part.trim();
                if (!s) return false;
                if (s.includes(' ')) {
                  const tokens = s.split(/\s+/);
                  const leaf = tokens[tokens.length - 1];
                  if (!this.matches(leaf)) return false;
                  let anc = this.parentElement;
                  for (let i = tokens.length - 2; i >= 0; i--) {
                    while (anc && !anc.matches(tokens[i])) anc = anc.parentElement;
                    if (!anc) return false;
                    anc = anc.parentElement;
                  }
                  return true;
                }
                const tagM = s.match(/^([a-z0-9_-]+)/i);
                if (tagM && this.tagName !== tagM[1].toUpperCase()) return false;
                for (const cm of s.matchAll(/\.([a-z0-9_-]+)/gi)) {
                  if (!String(this.className || '').split(/\s+/).includes(cm[1])) return false;
                }
                for (const am of s.matchAll(/\[([^\]=*~^$]+)(?:([*^$]?=)"([^"]*)")?\]/g)) {
                  const attrVal = this.getAttribute(am[1]);
                  if (am[2] === '=') { if (attrVal !== am[3]) return false; }
                  else if (am[2] === '*=') { if (!String(attrVal || '').toLowerCase().includes(am[3].toLowerCase())) return false; }
                  else if (attrVal == null) return false;
                }
                return true;
              });
            },
            closest(sel) {
              let cur = this;
              while (cur) { if (cur.matches(sel)) return cur; cur = cur.parentElement; }
              return null;
            },
            querySelectorAll(sel) {
              const out = [];
              const walk = node => {
                for (const c of node.children) {
                  if (c.matches(sel)) out.push(c);
                  walk(c);
                }
              };
              walk(this);
              return out;
            },
            querySelector(sel) { return this.querySelectorAll(sel)[0] || null; },
          };
          return el;
        };

        const docRoot = mkEl('body');
        // Dialog inside .cdk-overlay-pane (exact Angular Material 2026 structure)
        const dialogPane = mkEl('div', { className: 'cdk-overlay-pane' });
        const dialog = mkEl('mat-dialog-container', { className: 'mat-mdc-dialog-container' });
        const triggerIcon = mkEl('mat-icon', { className: 'material-symbols-outlined', text: 'arrow_drop_down', attrs: { 'aria-hidden': 'true' } });
        const triggerLabel = mkEl('span', { text: 'Rebound · new-game' });
        const selectorBtn = mkEl('button', { attrs: { 'aria-haspopup': 'menu', 'aria-expanded': 'false' } });
        selectorBtn.append(triggerLabel, triggerIcon);
        // A "Create new" button visible right inside the dialog (previously caused false positive in isProfileDropdownOpen!)
        const inlineCreateBtn = mkEl('button', { text: 'Create new instruction' });
        dialog.append(selectorBtn, inlineCreateBtn);
        dialogPane.append(dialog);
        docRoot.append(dialogPane);

        // Second overlay pane: the actual dropdown menu (initially hidden/closed)
        const menuPane = mkEl('div', { className: 'cdk-overlay-pane', visible: false });
        const menuPanel = mkEl('div', { className: 'mat-mdc-menu-panel', attrs: { role: 'menu' }, visible: false });
        const item1 = mkEl('button', { className: 'mat-mdc-menu-item', attrs: { role: 'menuitem' }, visible: false });
        item1.append(
          mkEl('mat-icon', { className: 'material-symbols-outlined', text: 'check', attrs: { 'aria-hidden': 'true' }, visible: false }),
          mkEl('span', { text: 'Rebound · jeux-mobiles', visible: false }),
          mkEl('button', { attrs: { 'aria-label': 'Delete' }, text: 'delete', visible: false })
        );
        const itemCreate = mkEl('button', { className: 'mat-mdc-menu-item', attrs: { role: 'menuitem' }, text: 'Create new instruction', visible: false });
        menuPanel.append(item1, itemCreate);
        menuPane.append(menuPanel);
        docRoot.append(menuPane);

        const isVis = el => Boolean(el && el._visible);
        const foundSel = P.findProfileSelector(dialog, isVis);
        const cleanCurName = P.readCurrentInstructionProfileName(dialog, isVis);
        const closedBeforeOpen = P.isProfileDropdownOpen(dialog, foundSel, docRoot, isVis) === false;

        // Open the dropdown menu
        selectorBtn.setAttribute('aria-expanded', 'true');
        for (const n of [menuPane, menuPanel, item1, ...item1.children, itemCreate]) n._visible = true;
        const openAfterClick = P.isProfileDropdownOpen(dialog, foundSel, docRoot, isVis) === true;
        const menuItems = P.findInstructionMenuItems(dialog, foundSel, docRoot, isVis);
        const matchedItem = menuItems.find(it => P.itemMatchesCandidateName(it, ['Rebound · jeux-mobiles']));
        const bulletNormMatch = P.normalizeInstructionName('Rebound \u2022  jeux-mobiles') === P.normalizeInstructionName('Rebound \u00b7 jeux-mobiles');

        // Decision idempotency: existing Rebound preset with same name (even if meta.key drifted) updates in place, never duplicates
        const cfgJ = P.buildInstructionConfig({ projects: [{ id: 'p-jm', name: 'jeux-mobiles', folder: '/workspace/jeux-mobiles', enabled: true, connected: true }] });
        const oldBlock = P.buildSystemInstructions({
          projects: [{ id: 'p-jm', name: 'jeux-mobiles', folder: '/workspace/old/jeux-mobiles', enabled: true, connected: true }],
          toolsByProject: {},
        });
        const decActiveSameName = P.resolvePresetInjectionDecision({
          forceNew: false,
          currentName: 'Rebound · jeux-mobiles',
          currentText: oldBlock,
          targetConfig: cfgJ,
        });
        const decSelectedSameName = P.resolvePresetInjectionDecision({
          forceNew: false,
          currentName: 'Rebound · jeux-mobiles',
          currentText: oldBlock,
          targetConfig: cfgJ,
          selectedName: 'Rebound · jeux-mobiles',
        });
        const decUserOther = P.resolvePresetInjectionDecision({
          forceNew: false,
          currentName: 'Translator',
          currentText: 'Translate everything to French.',
          targetConfig: cfgJ,
        });
        const decForceNew = P.resolvePresetInjectionDecision({
          forceNew: true,
          currentName: 'Rebound · jeux-mobiles',
          currentText: oldBlock,
          targetConfig: cfgJ,
        });
        const hasSingleFlightLock = /injectInFlight|injectingNow/.test(contentSrc56.slice(contentSrc56.indexOf('async function injectSystemInstructions'), contentSrc56.indexOf('async function ensurePersistentInjection')));

        // Simulate 4 successive injection cycles on the mock AI Studio dropdown (preset already exists -> 0 duplicates created)
        const savedPresets = [
          { name: 'Translator', text: 'Translate everything to French.' },
          { name: 'Rebound · jeux-mobiles', text: oldBlock },
        ];
        let activeIdx = 0; // starts on Translator
        let createClicks = 0;
        const runCycle = (forceNew = false) => {
          const cur = savedPresets[activeIdx];
          let dec = P.resolvePresetInjectionDecision({
            forceNew,
            currentName: cur.name,
            currentText: cur.text,
            targetConfig: cfgJ,
          });
          if (dec.action === 'create') {
            createClicks++;
            savedPresets.push({ name: dec.chosenName, text: 'updated' });
            activeIdx = savedPresets.length - 1;
            return 'created';
          }
          if (dec.action === 'update') {
            savedPresets[activeIdx].text = 'updated';
            return 'updated_active';
          }
          // Search dropdown items for matching preset
          const hitIdx = savedPresets.findIndex(pr => P.normalizeInstructionName(pr.name) === P.normalizeInstructionName(cfgJ.profileName));
          if (hitIdx !== -1) {
            activeIdx = hitIdx;
            const afterDec = P.resolvePresetInjectionDecision({
              forceNew: false,
              currentName: savedPresets[activeIdx].name,
              currentText: savedPresets[activeIdx].text,
              targetConfig: cfgJ,
              selectedName: savedPresets[activeIdx].name,
            });
            if (afterDec.action === 'update') {
              savedPresets[activeIdx].text = 'updated';
              return 'updated_selected';
            }
          }
          createClicks++;
          savedPresets.push({ name: cfgJ.profileName, text: 'updated' });
          activeIdx = savedPresets.length - 1;
          return 'created';
        };
        const c1 = runCycle(false); // Translator active -> selects & updates Rebound · jeux-mobiles
        const c2 = runCycle(false); // Rebound · jeux-mobiles active -> updates in place
        savedPresets[activeIdx].text = oldBlock; // simulate drifted meta.key
        const c3 = runCycle(false); // drifted key on same Rebound preset -> still updates in place
        activeIdx = 0; // switch back to Translator
        const c4 = runCycle(false); // selects & updates existing Rebound · jeux-mobiles again
        const countBeforeForce = savedPresets.filter(p => p.name === 'Rebound · jeux-mobiles').length;
        const c5 = runCycle(true);  // explicit + Create as new preset -> creates new
        const countAfterForce = savedPresets.filter(p => p.name === 'Rebound · jeux-mobiles').length;

        behavioralOk =
          foundSel === selectorBtn &&
          cleanCurName === 'Rebound · new-game' &&
          closedBeforeOpen &&
          openAfterClick &&
          matchedItem === item1 &&
          bulletNormMatch &&
          decActiveSameName.action === 'update' &&
          decSelectedSameName.action === 'update' &&
          decUserOther.action === 'select_or_create' &&
          decForceNew.action === 'create' &&
          hasSingleFlightLock &&
          c1 === 'updated_selected' &&
          c2 === 'updated_active' &&
          c3 === 'updated_active' &&
          c4 === 'updated_selected' &&
          countBeforeForce === 1 &&
          c5 === 'created' &&
          createClicks === 1 &&
          countAfterForce === 2;
        diag = {
          hasHelpers,
          foundSel: foundSel === selectorBtn,
          cleanCurName,
          closedBeforeOpen,
          openAfterClick,
          matchedItem: matchedItem === item1,
          bulletNormMatch,
          decActiveSameName,
          decSelectedSameName,
          decUserOther,
          decForceNew,
          hasSingleFlightLock,
          cycles: [c1, c2, c3, c4, c5],
          countBeforeForce,
          countAfterForce,
          createClicks,
        };
      }
      ok(
        'AI Studio preset idempotency handles CDK dialog overlays, mat-icon labels, aria-haspopup=menu, same-name updates without duplicates, and single-flight lock',
        hasHelpers && behavioralOk,
        JSON.stringify(diag)
      );
    }

    // 59. Gemini Web Auto-Continue stale completed plan guard & negative/conditional completion cue guard
    {
      const nowMs = Date.now();
      const stalePlanGt = {
        connectedServers: 1,
        runningJobs: 0,
        activeCalls: 0,
        pendingAccessCount: 0,
        hasPlan: true,
        totalSteps: 4,
        doneSteps: 4,
        remainingSteps: 0,
        blockedSteps: 0,
        nextStepTitle: '',
        planUpdatedAtMs: nowMs - 60000,
      };
      const stStalePlan = AC.classifyTurnState(
        {
          isGenerating: false,
          hasContinueButton: false,
          hasRetryButton: false,
          errorText: '',
          lastTurnText: '\u00c9tape 1 appliqu\u00e9e, je passe \u00e0 la suite des corrections.',
          groundTruth: stalePlanGt,
        },
        {
          previousTexts: [],
          consecutiveCount: 0,
          consecutiveRetries: 0,
          maxConsecutive: 8,
          continueMode: 'until_done',
          sessionActivitySinceMs: nowMs,
          nowMs,
        }
      );
      const stFreshPlan = AC.classifyTurnState(
        {
          isGenerating: false,
          hasContinueButton: false,
          hasRetryButton: false,
          errorText: '',
          lastTurnText: 'Derni\u00e8re v\u00e9rification pass\u00e9e.',
          groundTruth: Object.assign({}, stalePlanGt, { planUpdatedAtMs: nowMs + 500 }),
        },
        {
          previousTexts: [],
          consecutiveCount: 0,
          consecutiveRetries: 0,
          maxConsecutive: 8,
          continueMode: 'until_done',
          sessionActivitySinceMs: nowMs,
          nowMs: nowMs + 1000,
        }
      );
      const negFr = AC.hasExplicitCompletionCue("La t\u00e2che n'est pas encore termin\u00e9e, il reste des corrections.");
      const negEn = AC.hasExplicitCompletionCue('Not all done yet, moving to the next file.');
      const condFr = AC.hasExplicitCompletionCue('On commite d\u00e8s que tout est termin\u00e9.');
      const condEn = AC.hasExplicitCompletionCue('Notify me once everything is complete.');
      const questFr = AC.hasExplicitCompletionCue('Tout est termin\u00e9 ?');
      const quotedFr = AC.hasExplicitCompletionCue('La pastille affiche "tout est termin\u00e9" par erreur.');
      const fencedFr = AC.hasExplicitCompletionCue('```\nTout est termin\u00e9\n```\nOn continue.');
      const realDoneFr = AC.hasExplicitCompletionCue('Les tests sont verts, tout est termin\u00e9.');
      ok(
        'Auto-Continue ignores stale completed plans from prior sessions and rejects negated/conditional/quoted completion cues',
        stStalePlan.action === 'send_prompt' &&
          stStalePlan.reason === 'until_done_active' &&
          stFreshPlan.state === 'done' &&
          stFreshPlan.reason === 'mcp_plan_complete' &&
          negFr === false &&
          negEn === false &&
          condFr === false &&
          condEn === false &&
          questFr === false &&
          quotedFr === false &&
          fencedFr === false &&
          realDoneFr === true,
        JSON.stringify({ stStalePlan, stFreshPlan, negFr, negEn, condFr, condEn, questFr, quotedFr, fencedFr, realDoneFr })
      );
    }

    // 60. AI Studio protocol security & transport parity (WRITE_TOOLS, strict retry, token redaction, read_file strip, ext meta-tool filter)
    {
      const writeChecks = [
        'virtual_mouse',
        'fetch_url',
        'manage_worktree',
        'plan_manage',
        'request_access',
        'aistudio_extract_media',
        'aistudio_generate_media',
        'aistudio_spawn_swarm',
        'aistudio_ui_action',
        'aistudio_configure',
      ].every(t => P.isWriteTool(t) === true);
      const readChecks = ['read_file', 'batch_read', 'aistudio_get_state', 'aistudio_list_models']
        .every(t => P.isWriteTool(t) === false);

      const retryRead = P.shouldRetryMcpError('read_file', 'HTTP 503') && P.shouldRetryMcpError('read_file', 'timed out');
      const retryIdem = P.shouldRetryMcpError('write_file', 'HTTP 503') && !P.shouldRetryMcpError('write_file', 'timed out');
      const retryNonIdem = !P.shouldRetryMcpError('execute_command', 'HTTP 503') &&
        !P.shouldRetryMcpError('undo_change', 'Failed to fetch') &&
        !P.shouldRetryMcpError('git_push', 'HTTP 502') &&
        P.shouldRetryMcpError('undo_change', 'HTTP 404: session not found');

      const redacted = P.sanitizeMcpError(`POST ${LOOPBACK}:9491/mcp/secret_tok_99 failed`);
      const rawReadOut = 'File: config.json (3 lines)\n\n   1 | {\n   2 |   "ok": true\n   3 | }\n\n[hook note] info';
      const strippedJson = P.stripReadFileFormatting(rawReadOut);
      const parsedStripped = JSON.parse(strippedJson);
      const untouchedRaw = P.stripReadFileFormatting('{"raw": 1}');

      const extMeta = P.getMetaToolsForTransport('ext').map(t => t.name);
      const cdpMeta = P.getMetaToolsForTransport('cdp').map(t => t.name);
      const extPrompt = P.buildSystemInstructions({
        projects: [{ id: 'p1', name: 'demo', folder: 'D:/demo', enabled: true }],
        toolsByProject: { p1: [{ name: 'read_file', description: 'Read file', inputSchema: { type: 'object', properties: {} } }] },
        transport: 'ext',
      });
      const extDecls = P.buildGeminiFunctionDeclarationsForProjects(
        [{ id: 'p1', name: 'demo', enabled: true, connected: true }],
        { p1: [{ name: 'read_file', description: 'Read file', inputSchema: { type: 'object', properties: {} } }] },
        { transport: 'ext' }
      ).map(d => d.name);

      ok(
        'Protocol enforces side-effect WRITE_TOOLS, strict non-idempotent retry, token redaction, clean read_file stripping, and ext transport meta-tool filtering',
        writeChecks &&
          readChecks &&
          retryRead &&
          retryIdem &&
          retryNonIdem &&
          !redacted.includes('secret_tok_99') &&
          redacted.includes('/mcp/[REDACTED]') &&
          parsedStripped.ok === true &&
          untouchedRaw === '{"raw": 1}' &&
          !extMeta.includes('aistudio_spawn_swarm') &&
          !extMeta.includes('aistudio_extract_media') &&
          cdpMeta.includes('aistudio_spawn_swarm') &&
          !extPrompt.includes('aistudio_spawn_swarm') &&
          !extDecls.includes('aistudio_spawn_swarm'),
        JSON.stringify({ writeChecks, readChecks, retryRead, retryIdem, retryNonIdem, redacted, strippedJson, extMetaCount: extMeta.length, cdpMetaCount: cdpMeta.length })
      );
    }

    // 61. power.js transient error false-positive guard & TextEncoder UTF-8 SVG extraction
    {
      const prose429 = PWR.detectTransientTurnError('HTTP 429 and 503 are common status codes when an API sees high demand or something went wrong.');
      const proseQuestion = PWR.detectTransientTurnError('Why did the server return 503 under high demand?');
      const realMarker = PWR.detectTransientTurnError({
        textContent: 'Something went wrong (503)',
        querySelector: sel => (sel.includes('error') ? {} : null),
      });
      const realNotice = PWR.detectTransientTurnError('', ['503 service under high demand']);

      const fakeSvg = {
        outerHTML: '<svg xmlns="http://www.w3.org/2000/svg" width="120" height="120"><text>R\u00e9sum\u00e9 \u00e9\u00e0\u00e7</text>' + ' '.repeat(60) + '</svg>',
        closest: () => null,
        getBoundingClientRect: () => ({ width: 120, height: 120 }),
      };
      const fakeTurn = {
        querySelectorAll: sel => (sel === 'svg' ? [fakeSvg] : []),
      };
      const svgMedia = await PWR.extractGeneratedMediaFromTurnDom(fakeTurn, { filenamePrefix: 'utf8' });
      const decodedSvg = svgMedia.length ? Buffer.from(svgMedia[0].data, 'base64').toString('utf8') : '';

      ok(
        'detectTransientTurnError rejects conversational 429/503/high-demand prose while keeping real error markers/notices, and SVG extraction preserves UTF-8 cleanly',
        prose429.matched === false &&
          proseQuestion.matched === false &&
          realMarker.matched === true &&
          realNotice.matched === true &&
          svgMedia.length === 1 &&
          svgMedia[0].mimeType === 'image/svg+xml' &&
          decodedSvg.includes('R\u00e9sum\u00e9 \u00e9\u00e0\u00e7'),
        JSON.stringify({ prose429, proseQuestion, realMarker, realNotice, svgCount: svgMedia.length })
      );
    }

    // 62. S6 remote http rejection, F2 custom fallback model chain, and R6 telemetry origin check
    {
      const urlHttps = P.normalizeMcpUrl('https://demo.ts.net/mcp/tok');
      const urlLocal127 = P.normalizeMcpUrl('http://127.0.0.1:9494/mcp/tok');
      const urlLocalhost = P.normalizeMcpUrl('http://localhost:9494/mcp/tok');
      const urlRemoteHttp = P.normalizeMcpUrl('http://evil.example.com/mcp/tok');

      const customFb1 = PWR.pickNextFallbackModel('Alpha v2', [], ['Alpha v2', 'Beta v1', 'Gamma v1']);
      const customFb2 = PWR.pickNextFallbackModel('Alpha v2', ['Beta v1'], ['Alpha v2', 'Beta v1', 'Gamma v1']);
      const customFbNone = PWR.pickNextFallbackModel('Alpha v2', ['Beta v1', 'Gamma v1'], ['Alpha v2', 'Beta v1', 'Gamma v1']);

      const prevWin = global.window;
      let msgHandler = null;
      const receivedTelemetry = [];
      try {
        global.window = {
          location: { origin: 'https://aistudio.google.com' },
          addEventListener: (evt, fn) => { if (evt === 'message') msgHandler = fn; },
        };
        PWR.installPassiveNetworkTelemetry(t => receivedTelemetry.push(t));
        const sample = '{"usageMetadata":{"promptTokenCount":1200,"candidatesTokenCount":300,"totalTokenCount":1500}}';
        // Cross-origin message must be ignored
        msgHandler({ source: global.window, origin: 'https://attacker.example', data: { __reboundTelemetryBridge: 1, rawText: sample } });
        // Same-origin message must be accepted
        msgHandler({ source: global.window, origin: 'https://aistudio.google.com', data: { __reboundTelemetryBridge: 1, rawText: sample } });
      } finally {
        if (prevWin === undefined) delete global.window;
        else global.window = prevWin;
      }

      ok(
        'S6 rejects non-loopback http:// MCP URLs, F2 supports configurable fallback chains, and R6 enforces same-origin telemetry',
        urlHttps === 'https://demo.ts.net/mcp/tok' &&
          urlLocal127 === 'http://127.0.0.1:9494/mcp/tok' &&
          urlLocalhost === 'http://localhost:9494/mcp/tok' &&
          urlRemoteHttp === '' &&
          customFb1 === 'Beta v1' &&
          customFb2 === 'Gamma v1' &&
          customFbNone === '' &&
          receivedTelemetry.length === 1 &&
          receivedTelemetry[0].totalTokens === 1500,
        JSON.stringify({ urlHttps, urlLocal127, urlLocalhost, urlRemoteHttp, customFb1, customFb2, customFbNone, receivedTelemetry })
      );

      // D-0006 web-tool safety guard + automatic multi-file downloads permission & setup
      const bgSrc = fs.readFileSync(path.join(EXT_DIR, 'background.js'), 'utf8');
      const contentSrc = fs.readFileSync(path.join(EXT_DIR, 'content.js'), 'utf8');
      ok(
        'Extension enables automatic multi-file downloads (contentSettings) and enforces D-0006 webToolsActive guard',
        manifest.permissions.includes('contentSettings') &&
          bgSrc.includes('ensureAutoMultiDownloadsAllowed') &&
          bgSrc.includes('chrome.contentSettings.automaticDownloads') &&
          bgSrc.includes('const webToolsActive = Boolean(msg.webToolsActive)') &&
          contentSrc.includes('function hasActiveWebTools()') &&
          contentSrc.includes('webToolsActive: hasActiveWebTools()'),
        'manifest/background/content missing multi-download or webToolsActive guard'
      );

      // 63. Direct-editable Max Consecutive Turns + quick presets (8, 15, 25, 50, 100, ∞) in both cockpits
      const acSrc = fs.readFileSync(path.join(EXT_DIR, 'autocontinue.js'), 'utf8');
      const hasContentEditableTurns =
        contentSrc.includes("turnInput.dataset.role = 'max-turns-input'") &&
        contentSrc.includes('quickTurnPresets') &&
        contentSrc.includes("{ value: 8, label: '8' }") &&
        contentSrc.includes("{ value: 15, label: '15' }") &&
        contentSrc.includes("{ value: 25, label: '25' }") &&
        contentSrc.includes("{ value: 50, label: '50' }") &&
        contentSrc.includes("{ value: 100, label: '100' }") &&
        contentSrc.includes("{ value: 0, label: '∞' }") &&
        !contentSrc.includes("window.prompt('Max consecutive auto turns");
      const hasAcEditableTurns =
        acSrc.includes("maxInp.dataset.role = 'max-turns-input'") &&
        acSrc.includes('quickPresets') &&
        acSrc.includes("{ value: 8, label: '8' }") &&
        acSrc.includes("{ value: 15, label: '15' }") &&
        acSrc.includes("{ value: 25, label: '25' }") &&
        acSrc.includes("{ value: 50, label: '50' }") &&
        acSrc.includes("{ value: 100, label: '100' }") &&
        acSrc.includes("{ value: 0, label: '∞' }") &&
        !acSrc.includes("window.prompt('Max consecutive auto-continues");
      const capChecks =
        AC.normalizeTurnCap(37, 8) === 37 &&
        AC.normalizeTurnCap(50, 8) === 50 &&
        AC.normalizeTurnCap(0, 8) === 0 &&
        AC.normalizeTurnCap(9999, 8) === 5000 &&
        AC.formatTurnCap(0) === '∞' &&
        AC.formatTurnCap(37) === '37';
      ok(
        'Both AI Studio & Gemini Web cockpits use direct-editable max-turns input (0..5000, 0=∞) with quick presets row underneath',
        hasContentEditableTurns && hasAcEditableTurns && capChecks,
        JSON.stringify({ hasContentEditableTurns, hasAcEditableTurns, capChecks })
      );
    }

    // 63. Vague 1A: Native Gemini Usage Tracker (jSf9Qc), Claude.ai 90% detector (EN/FR), per-profile promptPreset, & no AI Studio project selector on Gemini Web
    {
      const acSrc = fs.readFileSync(path.join(EXT_DIR, 'autocontinue.js'), 'utf8');
      const usageMainSrc = fs.readFileSync(path.join(EXT_DIR, 'gemini-usage-main.js'), 'utf8');
      const contentSrc = fs.readFileSync(path.join(EXT_DIR, 'content.js'), 'utf8');

      // 63a. Manifest declares gemini-usage-main.js (MAIN world) & claude.ai support, side-by-side non-colliding keys
      const hasGeminiMainCs = manifest.content_scripts.some(
        cs => cs.world === 'MAIN' && cs.run_at === 'document_start' && (cs.js || []).includes('gemini-usage-main.js') && (cs.matches || []).includes('https://gemini.google.com/*')
      );
      const hasClaudeCs = manifest.content_scripts.some(
        cs => (cs.matches || []).includes('https://claude.ai/*') && (cs.js || []).includes('autocontinue.js')
      );
      const hasClaudeHostPerm = (manifest.host_permissions || []).includes('https://claude.ai/*');

      // Realistic batchexecute jSf9Qc multi-chunk payload (same shape as Gemini /usage)
      const innerPayload = JSON.stringify([
        null,
        [
          [42, 0.92, 1, [[1797400000]]],
          [120, 0.45, 2, [[1797900000]]],
          [5, 0.1, 4, [[1797500000]]],
        ],
      ]);
      const rawBatchResp = `)]}'\n\n123\n${JSON.stringify([['wrb.fr', 'jSf9Qc', innerPayload, null, null, null, 'generic']])}\n55\n[["di",12]]`;
      const parsedGemini = AC.parseGeminiUsageResponse(rawBatchResp);
      const acct0 = AC.getGeminiAccountContext('/app/abc');
      const acct2 = AC.getGeminiAccountContext('/u/2/app/xyz');
      const gemWrapEn = AC.buildContinuationPrompt(
        { lastTurnText: 'Step 2 complete.', usageQuota: { pct: 92, source: 'gemini_5h' }, contextPct: 92 },
        { maxConsecutive: 0, autoWrapUpEnabled: true, autoWrapUpPct: 90 },
        3
      );
      const gemWrapFr = AC.buildContinuationPrompt(
        { lastTurnText: '\u00c9tape 2 termin\u00e9e.', usageQuota: { pct: 92, source: 'gemini_5h' }, contextPct: 92 },
        { maxConsecutive: 0, autoWrapUpEnabled: true, autoWrapUpPct: 90 },
        3
      );

      ok(
        'Vague 1A (1/4): Native Gemini usage tracker parses jSf9Qc 5h/7d quotas, isolates /u/N accounts, runs side-by-side, and triggers 90% wrap-up',
        hasGeminiMainCs &&
          hasClaudeCs &&
          hasClaudeHostPerm &&
          usageMainSrc.includes('__reboundGeminiUsageToken') &&
          !usageMainSrc.includes('GEMINI_AT_TOKEN') &&
          parsedGemini &&
          parsedGemini.pct5h === 92 &&
          parsedGemini.pct7d === 45 &&
          parsedGemini.resetTime5h === 1797400000 &&
          parsedGemini.resetTime7d === 1797900000 &&
          acct0.accountId === '0' &&
          acct0.accountPrefix === '' &&
          acct0.apiUrl.endsWith('/_/BardChatUi/data/batchexecute?rpcids=jSf9Qc&source-path=/usage') &&
          acct2.accountId === '2' &&
          acct2.accountPrefix === '/u/2' &&
          acct2.apiUrl.includes('/u/2/_/BardChatUi/data/batchexecute?rpcids=jSf9Qc&source-path=/usage') &&
          acct2.dataKey === 'reboundGeminiUsageData_u2' &&
          /Gemini 5h usage quota 92% >= 90%/i.test(gemWrapEn) &&
          /quota Gemini 5h 92% >= 90%/i.test(gemWrapFr),
        JSON.stringify({ hasGeminiMainCs, hasClaudeCs, parsedGemini, acct0, acct2, gemWrapEn, gemWrapFr })
      );

      // 63b. Realistic Claude.ai DOM fixtures (EN 90%, FR 90%, near-limit, rate-limit, and conversational prose rejection)
      const makeDomNode = (tag, attrs, text, parent) => {
        const node = {
          tagName: String(tag || 'DIV').toUpperCase(),
          isConnected: true,
          attrs: Object.assign({}, attrs || {}),
          textContent: String(text || ''),
          children: [],
          parentElement: parent || null,
          disabled: false,
          getAttribute(k) { return Object.prototype.hasOwnProperty.call(this.attrs, k) ? this.attrs[k] : null; },
          getBoundingClientRect() { return { width: 240, height: 32 }; },
          getClientRects() { return [{ width: 240, height: 32 }]; },
          closest(sel) {
            let cur = this;
            while (cur) {
              const parts = String(sel).split(',').map(s => s.trim());
              for (const p of parts) {
                if (p === '#rebound-autocontinue-host' && cur.attrs.id === 'rebound-autocontinue-host') return cur;
                if (p === '[data-testid="assistant-message"]' && cur.attrs['data-testid'] === 'assistant-message') return cur;
                if (p === '[data-testid="user-message"]' && cur.attrs['data-testid'] === 'user-message') return cur;
                if (p === '.font-claude-message' && String(cur.attrs.class || '').includes('font-claude-message')) return cur;
              }
              cur = cur.parentElement;
            }
            return null;
          },
        };
        if (parent) parent.children.push(node);
        return node;
      };
      const makeClaudeDoc = (nodesBySel) => ({
        title: 'Refactor API - Claude',
        querySelectorAll(sel) { return nodesBySel[sel] || []; },
        querySelector(sel) { const arr = nodesBySel[sel] || []; return arr[0] || null; },
      });

      const claudeAdapter = AC.getAdapterForHost('claude.ai');
      const enBanner = makeDomNode('div', { role: 'status' }, "You've used 90% of your session limit. Resets in 2 hours.");
      const frBanner = makeDomNode('div', { role: 'alert' }, 'Vous avez utilis\u00e9 90 % de votre limite de session.');
      const proseTurn = makeDomNode('div', { 'data-testid': 'assistant-message' }, '');
      const proseBannerInsideTurn = makeDomNode('div', { role: 'alert' }, "Example: You've used 90% of your session limit.", proseTurn);
      const rlBanner = makeDomNode('div', { role: 'alert' }, '5-hour limit reached · resets at 21:30');

      const claudeHitEn = claudeAdapter.detectUsageWarning(makeClaudeDoc({ '[role="status"]': [enBanner] }));
      const claudeHitFr = claudeAdapter.detectUsageWarning(makeClaudeDoc({ '[role="alert"]': [frBanner] }));
      const claudeIgnoredProse = claudeAdapter.detectUsageWarning(makeClaudeDoc({ '[role="alert"]': [proseBannerInsideTurn] }));
      const claudeRateLimit = claudeAdapter.detectRateLimit(makeClaudeDoc({ '[role="alert"]': [rlBanner] }), new Date(2026, 11, 15, 19, 0, 0).getTime());

      const claudeWrapEn = AC.buildContinuationPrompt(
        { lastTurnText: 'Finished module A.', usageQuota: claudeHitEn, contextPct: claudeHitEn ? claudeHitEn.pct : 0 },
        { maxConsecutive: 0, autoWrapUpEnabled: true, autoWrapUpPct: 90 },
        2
      );
      const claudeWrapFr = AC.buildContinuationPrompt(
        { lastTurnText: 'Module A termin\u00e9.', usageQuota: claudeHitFr, contextPct: claudeHitFr ? claudeHitFr.pct : 0 },
        { maxConsecutive: 0, autoWrapUpEnabled: true, autoWrapUpPct: 90 },
        2
      );
      const frTokParsed = PWR.parseDomTokenCounter('950\u202f000 / 1\u202f048\u202f576 jetons');

      ok(
        'Vague 1A (2/4): Claude.ai adapter detects 90% EN/FR banners & rate-limit, ignores assistant prose, triggers wrap-up, and UI declares supported platforms',
        Boolean(claudeAdapter) &&
          claudeAdapter.id === 'claude' &&
          claudeHitEn && claudeHitEn.matched && claudeHitEn.pct === 90 &&
          claudeHitFr && claudeHitFr.matched && claudeHitFr.pct === 90 &&
          claudeIgnoredProse === null &&
          claudeRateLimit && claudeRateLimit.limited && claudeRateLimit.resetLabel === '21:30' &&
          /Claude usage alert 90% >= 90%/i.test(claudeWrapEn) &&
          /alerte quota Claude 90% >= 90%/i.test(claudeWrapFr) &&
          Array.isArray(AC.SUPPORTED_QUOTA_PLATFORMS) &&
          AC.SUPPORTED_QUOTA_PLATFORMS.length === 2 &&
          acSrc.includes('Supported: Gemini Web · Claude.ai') &&
          frTokParsed && frTokParsed.totalTokens === 950000 && frTokParsed.contextWindow === 1048576 &&
          contentSrc.includes('const domTokNow = PWR.readDomTokenCount(document)'),
        JSON.stringify({ claudeHitEn, claudeHitFr, claudeIgnoredProse, claudeRateLimit, frTokParsed })
      );

      // 63c. Default prompt style persisted and isolated per Chrome profile (chrome.storage.local + CDP fallback)
      const mkProfileStorage = () => {
        const bag = {};
        return {
          get(keys, cb) {
            const out = {};
            for (const k of keys) if (Object.prototype.hasOwnProperty.call(bag, k)) out[k] = bag[k];
            if (cb) cb(out);
            return Promise.resolve(out);
          },
          set(obj, cb) {
            Object.assign(bag, obj);
            if (cb) cb();
            return Promise.resolve();
          },
        };
      };
      const profileA = mkProfileStorage();
      const profileB = mkProfileStorage();
      await AC.savePromptPresetForProfile('dev', { chromeStorage: profileA, hostname: 'gemini.google.com', accountId: '0' });
      await AC.savePromptPresetForProfile('general', { chromeStorage: profileB, hostname: 'gemini.google.com', accountId: '0' });
      const loadedA = await AC.loadPromptPresetForProfile({ chromeStorage: profileA, hostname: 'gemini.google.com', accountId: '0' });
      const loadedB = await AC.loadPromptPresetForProfile({ chromeStorage: profileB, hostname: 'gemini.google.com', accountId: '0' });

      const cdpStore = {};
      const mockCdpSend = async msg => {
        if (msg.type === 'SET_AUTOCONTINUE_PROFILE_PREFS') {
          cdpStore[msg.profileKey] = msg.promptPreset;
          return { ok: true, profileKey: msg.profileKey, promptPreset: msg.promptPreset };
        }
        if (msg.type === 'GET_AUTOCONTINUE_PROFILE_PREFS') {
          return { ok: true, profileKey: msg.profileKey, promptPreset: cdpStore[msg.profileKey] || 'general' };
        }
        return { ok: false };
      };
      await AC.savePromptPresetForProfile('dev', { cdpSend: mockCdpSend, profileName: 'Profile 1' });
      const loadedCdp1 = await AC.loadPromptPresetForProfile({ cdpSend: mockCdpSend, profileName: 'Profile 1' });
      const loadedCdp2 = await AC.loadPromptPresetForProfile({ cdpSend: mockCdpSend, profileName: 'Profile 2' });

      ok(
        'Vague 1A (3/4): Default prompt style (promptPreset) persists and stays isolated per Chrome profile (extension storage + CDP fallback)',
        loadedA.preset === 'dev' &&
          loadedA.source === 'chrome.storage.local' &&
          loadedB.preset === 'general' &&
          loadedB.source === 'chrome.storage.local' &&
          loadedCdp1.preset === 'dev' &&
          loadedCdp1.source === 'cdp_profile_prefs' &&
          loadedCdp2.preset === 'general',
        JSON.stringify({ loadedA, loadedB, loadedCdp1, loadedCdp2 })
      );

      // 63d. No AI Studio project selector on Gemini Web (or Claude.ai)
      const gemAdapter2 = AC.getAdapterForHost('gemini.google.com');
      ok(
        'Vague 1A (4/4): Gemini Web & Claude.ai disable the AI Studio project selector strip',
        gemAdapter2 && gemAdapter2.supportsProjectSelector === false &&
          claudeAdapter && claudeAdapter.supportsProjectSelector === false &&
          acSrc.includes('const allowProjectSelector = adapter.supportsProjectSelector !== false;') &&
          acSrc.includes('if (allowProjectSelector && !adapter.supportsToolBridge && activeProjs.length)'),
        JSON.stringify({ gemSupportsProj: gemAdapter2 && gemAdapter2.supportsProjectSelector, claudeSupportsProj: claudeAdapter && claudeAdapter.supportsProjectSelector })
      );

      // 64. Full Trust mode prefers "Always allow" / "Toujours autoriser" over "Allow once" / "Autoriser une fois"
      const fullOpts = { trustMode: 'full' };
      const stdOpts = { trustMode: 'standard' };
      const fullAlwaysEn = AC.isAllowButtonLabel('Always allow', true, fullOpts);
      const fullAlwaysFr = AC.isAllowButtonLabel('Toujours autoriser', true, fullOpts);
      const fullOnceEn = AC.isAllowButtonLabel('Allow once', true, fullOpts);
      const fullOnceFr = AC.isAllowButtonLabel('Autoriser une fois', true, fullOpts);
      const stdAlwaysEn = AC.isAllowButtonLabel('Always allow', true, stdOpts);
      const stdOnceEn = AC.isAllowButtonLabel('Allow once', true, stdOpts);
      const fullAlwaysNoCtx = AC.isAllowButtonLabel('Always allow', false, fullOpts);
      const fullDeny = AC.isAllowButtonLabel('Ne pas autoriser', true, fullOpts);
      const scopedFull = AC.resolveScopedGroundTruth(
        { trustMode: 'standard', servers: [{ port: 9511, name: 'rebound-mcp', folder: 'D:/p/rebound-mcp', trustMode: 'full' }] },
        { projectScope: 'rebound-mcp' }
      );
      ok(
        'Full Trust (trustMode=full) prefers Always allow / Toujours autoriser over Allow once and propagates via groundTruth',
        fullAlwaysEn === 6 &&
          fullAlwaysFr === 6 &&
          fullAlwaysEn > fullOnceEn &&
          fullAlwaysFr > fullOnceFr &&
          stdOnceEn === 5 &&
          stdAlwaysEn === 2 &&
          stdOnceEn > stdAlwaysEn &&
          fullAlwaysNoCtx === 0 &&
          fullDeny === 0 &&
          scopedFull && scopedFull.trustMode === 'full' &&
          acSrc.includes('adapter.findAllowButton(document, getAllowButtonOpts())'),
        JSON.stringify({ fullAlwaysEn, fullAlwaysFr, fullOnceEn, fullOnceFr, stdOnceEn, stdAlwaysEn, fullAlwaysNoCtx, fullDeny, scopedTrust: scopedFull && scopedFull.trustMode })
      );

      // 65. Auto-Continue Draft state releases on typing pause, manual submit, and ignores add/upload buttons in preview wrappers
      ok(
        'Auto-Continue Draft state schedules re-eval on typing pause, clears on Enter/Send, and ignores add/upload buttons',
        acSrc.includes('const remTypingMs = Math.max(250, 2600 - (Date.now() - state.lastComposerInputAt));') &&
          acSrc.includes("if (hasDraft && (state.status === 'composer_draft' || state.status === 'composer_attachment'))") &&
          acSrc.includes('hasExplicitCompletionCue(lastAttTxt)') &&
          acSrc.includes('ajouter|importer|joindre'),
        'Draft release guards missing in autocontinue.js'
      );

      // 66. AI Studio pill hides empty shell, renders immediately before GET_STATE, and clears right-hand Run Settings sidebar
      ok(
        'AI Studio pill hides when empty, renders Connecting state on mount, and avoids right-hand Run Settings sidebar',
        contentSrc.includes('.pill:empty { display: none; }') &&
          contentSrc.includes('let initialStateLoaded = false;') &&
          contentSrc.includes("? 'Rebound · Connecting...'") &&
          /renderPill\(\);\r?\n\s*positionWrapAboveChatBar\(true\);/.test(contentSrc) &&
          contentSrc.includes('ms-right-side-panel, [class*="right-side-panel"], [class*="run-settings"], [class*="right-panel"], aside'),
        'AI Studio pill empty/sidebar overlap guards missing in content.js'
      );

      // 67. Gemini Web Auto-Continue never stays stuck in Live (generating) once response actions are visible or after generating flips false
      const gemAd = AC.ADAPTERS && typeof AC.ADAPTERS.get === 'function' ? AC.ADAPTERS.get('gemini') : null;
      const mkVisEl = (tag, attrs) => Object.assign({
        tagName: tag.toUpperCase(),
        isConnected: true,
        getAttribute: k => (attrs && attrs[k]) || null,
        closest: () => null,
        getBoundingClientRect: () => ({ width: 24, height: 24, top: 10, left: 10, right: 34, bottom: 34 }),
        getClientRects: () => [{ width: 24, height: 24 }],
      }, attrs || {});
      const staleAvatar = mkVisEl('bard-avatar', { 'is-loading': 'true' });
      const msgActions = mkVisEl('message-actions');
      const finishedTurn = {
        isConnected: true,
        textContent: 'Reste \u00e0 ex\u00e9cuter d\u00e8s la reprise\n1. Finaliser git commit.\nR\u00e9ponds \u00ab continue \u00bb pour encha\u00eener imm\u00e9diatement.',
        cloneNode: () => ({ querySelectorAll: () => [], textContent: 'Reste \u00e0 ex\u00e9cuter d\u00e8s la reprise\nR\u00e9ponds \u00ab continue \u00bb pour encha\u00eener imm\u00e9diatement.' }),
        contains: el => el === staleAvatar || el === msgActions,
        querySelectorAll: sel => {
          if (sel.includes('message-actions')) return [msgActions];
          if (sel.includes('bard-avatar')) return [staleAvatar];
          return [];
        },
      };
      const fakeFinishedDoc = {
        querySelectorAll: sel => (sel === 'model-response' ? [finishedTurn] : []),
      };
      const prevWinSt = global.window;
      global.window = { getComputedStyle: () => ({ display: 'flex', visibility: 'visible', opacity: '1' }) };
      const stillGenWhenActionsVisible = gemAd ? gemAd.isGenerating(fakeFinishedDoc) : true;
      if (prevWinSt === undefined) delete global.window; else global.window = prevWinSt;
      const decResumeCue = AC.classifyTurnState(
        {
          isGenerating: false,
          lastTurnText: 'A2 \u2014 Amorce lanc\u00e9e : carnet-ask.py veille d\u00e9marr\u00e9 en t\u00e2che de fond (job-9).\nReste \u00e0 ex\u00e9cuter d\u00e8s la reprise\n1. Finaliser git commit + git push.\nR\u00e9ponds \u00ab continue \u00bb pour encha\u00eener imm\u00e9diatement sur le commit/push et la fin du Sous-plan A.',
        },
        { previousTexts: [], consecutiveCount: 0, maxConsecutive: 8, continueMode: 'cues_only' }
      );
      ok(
        'Gemini Web Auto-Continue exits Live when response actions are visible despite stale loading avatar and clears generating in O(1) skip',
        stillGenWhenActionsVisible === false &&
          decResumeCue && decResumeCue.action === 'send_prompt' &&
          (acSrc.match(/state\.status !== 'generating' &&/g) || []).length >= 2 &&
          acSrc.includes('if (lastTurnHasActions) return false;'),
        JSON.stringify({ stillGenWhenActionsVisible, decResumeCue })
      );

      // 68. Gemini Web Draft attachment DOM test: empty preview shells & add/icon-only buttons never trigger Draft, real preview does, and post-submit grace protects transition
      const prevWinDr = global.window;
      global.window = { innerWidth: 1280, innerHeight: 800, getComputedStyle: () => ({ display: 'flex', visibility: 'visible', opacity: '1' }) };
      const mkDraftZone = (previewNodes, blobImgs) => {
        const comp = {
          isConnected: true,
          closest: s => (String(s || '').includes('input-container') ? zone : null),
          getBoundingClientRect: () => ({ width: 500, height: 48, top: 700, left: 200, right: 700, bottom: 748 }),
          getClientRects: () => [{ width: 500, height: 48 }],
        };
        const zone = {
          querySelectorAll: sel => {
            if (sel.includes('blob:') || sel.includes('data:image/')) return blobImgs || [];
            if (sel.includes('uploader-file-preview') || sel.includes('file-preview')) return previewNodes || [];
            return [];
          },
        };
        return {
          querySelector: sel => (sel.includes('contenteditable') || sel.includes('rich-textarea') ? comp : null),
          querySelectorAll: sel => (sel.includes('contenteditable') || sel.includes('rich-textarea') ? [comp] : []),
        };
      };
      const addIconBtn = mkVisEl('button', { 'aria-label': 'Add file', textContent: 'add_2' });
      const blankIconBtn = mkVisEl('button', { textContent: '' });
      const emptyShellPreview = Object.assign(mkVisEl('uploader-file-preview', { textContent: '' }), {
        getBoundingClientRect: () => ({ width: 320, height: 44, top: 650, left: 200, right: 520, bottom: 694 }),
        querySelectorAll: sel => (sel === 'button' ? [addIconBtn, blankIconBtn] : []),
      });
      const realBlobImg = Object.assign(mkVisEl('img', { src: 'blob:https://gemini.google.com/abc-123', className: 'thumb', alt: 'upload' }), {
        getBoundingClientRect: () => ({ width: 64, height: 64, top: 650, left: 200, right: 264, bottom: 714 }),
      });
      const falseDraftOnEmptyShell = gemAd ? gemAd.hasComposerAttachment(mkDraftZone([emptyShellPreview], [])) : true;
      const realDraftOnBlobImg = gemAd ? gemAd.hasComposerAttachment(mkDraftZone([], [realBlobImg])) : false;
      if (prevWinDr === undefined) delete global.window; else global.window = prevWinDr;
      ok(
        'Gemini Web Draft attachment detection ignores empty preview shells/icon-only add buttons, detects real staged images, and guards post-submit grace',
        falseDraftOnEmptyShell === false &&
          realDraftOnBlobImg === true &&
          acSrc.includes('const inPostSubmitGrace = Boolean(state.lastUserSubmitAt && (Date.now() - state.lastUserSubmitAt < 2200));') &&
          fs.readFileSync(path.join(ROOT, 'interface', 'app.css'), 'utf8').includes('.studio-binary-notice') &&
          fs.readFileSync(path.join(ROOT, 'interface', 'app.css'), 'utf8').includes('allow-discrete'),
        JSON.stringify({ falseDraftOnEmptyShell, realDraftOnBlobImg })
      );

      // 69. Gemini Web no_turn_text fix: trims trailing empty/hidden model-response shells without hiding pending user turns, and falls back to shadowRoot/content nodes
      const prevWinNt = global.window;
      global.window = { innerWidth: 1280, innerHeight: 800, getComputedStyle: () => ({ display: 'block', visibility: 'visible', opacity: '1' }) };
      const realTurnNt = Object.assign(mkVisEl('model-response', {
        textContent: 'R\u00e9ponds \u00ab continue \u00bb pour lire les 2 derniers onglets.',
      }), {
        cloneNode: () => ({ querySelectorAll: () => [], textContent: 'R\u00e9ponds \u00ab continue \u00bb pour lire les 2 derniers onglets.' }),
        querySelectorAll: () => [],
        compareDocumentPosition: () => 2, // user turn precedes realTurnNt
      });
      const strayEmptyTail = Object.assign(mkVisEl('model-response', { textContent: '' }), {
        cloneNode: () => ({ querySelectorAll: () => [], textContent: '' }),
        querySelectorAll: () => [],
      });
      const prevUserTurn = Object.assign(mkVisEl('user-query', { textContent: 'continue' }), {
        querySelectorAll: () => [],
      });
      const docWithStrayTail = {
        querySelectorAll: sel => {
          if (sel === 'model-response') return [realTurnNt, strayEmptyTail];
          if (sel === 'user-query') return [prevUserTurn];
          return [];
        },
      };
      const turnsTrimmed = gemAd ? gemAd.findModelTurns(docWithStrayTail) : [];
      const trimmedText = gemAd && turnsTrimmed.length ? gemAd.extractTurnText(turnsTrimmed[turnsTrimmed.length - 1]) : '';
      // Shadow DOM fallback when cloneNode yields empty text
      const shadowTurn = {
        isConnected: true,
        nodeType: 1,
        tagName: 'MODEL-RESPONSE',
        cloneNode: () => ({ querySelectorAll: () => [], textContent: '' }),
        querySelectorAll: () => [],
        shadowRoot: {
          childNodes: [{ nodeType: 3, nodeValue: 'R\u00e9ponds \u00ab continue \u00bb pour livrer le fichier.' }],
        },
      };
      const shadowExtracted = gemAd ? gemAd.extractTurnText(shadowTurn) : '';
      // Pending unanswered user turn must still be preserved when user-query follows previous model turn
      const olderTurn = Object.assign(mkVisEl('model-response', { textContent: '\u00c9tape 1 faite.' }), {
        cloneNode: () => ({ querySelectorAll: () => [], textContent: '\u00c9tape 1 faite.' }),
        querySelectorAll: () => [],
        compareDocumentPosition: () => 4, // newer user turn follows olderTurn
      });
      const docPending = {
        querySelectorAll: sel => {
          if (sel === 'model-response') return [olderTurn, strayEmptyTail];
          if (sel === 'user-query') return [prevUserTurn];
          return [];
        },
      };
      const turnsPending = gemAd ? gemAd.findModelTurns(docPending) : [];
      if (prevWinNt === undefined) delete global.window; else global.window = prevWinNt;
      ok(
        'Gemini Web findModelTurns trims stray empty trailing shells, preserves pending turns, and extractTurnText reads shadowRoot fallback',
        turnsTrimmed.length === 1 &&
          turnsTrimmed[0] === realTurnNt &&
          trimmedText.includes('continue') &&
          shadowExtracted.includes('continue') &&
          turnsPending.length === 2,
        JSON.stringify({ trimmedLen: turnsTrimmed.length, trimmedText, shadowExtracted, pendingLen: turnsPending.length })
      );

      // 70. Gemini Web React + Base UI frontend (e.g. Google Pro AI accounts): ARIA turn groups "Gemini (turn N)" / "You (turn N)", Response actions toolbar, Ask Gemini composer & connector hints
      const prevWinReact = global.window;
      global.window = { innerWidth: 1280, innerHeight: 800, getComputedStyle: () => ({ display: 'block', visibility: 'visible', opacity: '1' }) };
      const reactToolbar = Object.assign(mkVisEl('div', {
        role: 'toolbar',
        'aria-label': 'Response actions',
        textContent: 'Good response Bad response Copy response',
      }), {
        querySelectorAll: () => [],
      });
      const reactModelTurn7 = Object.assign(mkVisEl('div', {
        role: 'group',
        'aria-label': 'Gemini (turn 7)',
        textContent: 'Suite imm\u00e9diate : \u00e9crire le dossier TikTok-of-Trois/previs/v4-bench/ (@Rebound Mcp/video-of-trois).',
      }), {
        cloneNode: () => ({
          querySelectorAll: sel => (String(sel || '').includes('[role="toolbar"]') ? [{ remove() {} }] : []),
          textContent: 'Suite imm\u00e9diate : \u00e9crire le dossier TikTok-of-Trois/previs/v4-bench/ (@Rebound Mcp/video-of-trois).',
        }),
        querySelectorAll: sel => (String(sel || '').includes('Response actions') || String(sel || '').includes('toolbar') ? [reactToolbar] : []),
        compareDocumentPosition: () => 2, // user precedes model
        contains: child => child === reactToolbar,
      });
      const reactUserTurn7 = Object.assign(mkVisEl('div', {
        role: 'group',
        'aria-label': 'You (turn 7)',
        textContent: 'Lance B3 sur la branche prototype/v4-bench.',
      }), {
        querySelectorAll: () => [],
        compareDocumentPosition: () => 4,
      });
      const reactComposer = Object.assign(mkVisEl('textarea', {
        'aria-label': 'Ask Gemini',
        textContent: '',
      }), {
        tagName: 'TEXTAREA',
      });
      const reactDoc = {
        querySelectorAll: sel => {
          if (sel === '[aria-label]') return [reactUserTurn7, reactModelTurn7];
          if (sel.includes('textarea[aria-label*="Gemini" i]')) return [reactComposer];
          return [];
        },
      };
      const reactModels = gemAd ? gemAd.findModelTurns(reactDoc) : [];
      const reactUsers = gemAd ? gemAd.findUserTurns(reactDoc) : [];
      const reactText = reactModels.length ? gemAd.extractTurnText(reactModels[reactModels.length - 1]) : '';
      const reactGen = gemAd ? gemAd.isGenerating(reactDoc) : true;
      const reactPending = gemAd ? gemAd.hasPendingUnansweredUserTurn(reactDoc) : true;
      const reactComp = gemAd ? gemAd.findComposer(reactDoc) : null;
      const reactHints = gemAd ? gemAd.detectConnectorHints(reactDoc) : '';
      // Structural toolbar fallback when aria-label does not follow "Gemini (turn N)"
      const fallbackTurn = Object.assign(mkVisEl('article', {
        textContent: 'G\u00e9n\u00e9rer maintenant les scripts B3 ? Suite imm\u00e9diate.',
      }), {
        cloneNode: () => ({ querySelectorAll: () => [], textContent: 'G\u00e9n\u00e9rer maintenant les scripts B3 ? Suite imm\u00e9diate.' }),
        querySelectorAll: () => [],
      });
      const fallbackBar = Object.assign(mkVisEl('div', {
        role: 'toolbar',
        'aria-label': 'Response actions',
      }), {
        closest: s => (String(s || '').includes('article') ? fallbackTurn : null),
      });
      const fallbackDoc = {
        querySelectorAll: sel => (String(sel || '').includes('Response actions') ? [fallbackBar] : []),
      };
      const fallbackModels = gemAd ? gemAd.findModelTurns(fallbackDoc) : [];
      if (prevWinReact === undefined) delete global.window; else global.window = prevWinReact;
      ok(
        'Gemini Web React + Base UI DOM: detects Gemini/You ARIA turn groups, Response actions toolbar, Ask Gemini composer, connector hints, and structural fallback',
        reactModels.length === 1 &&
          reactModels[0] === reactModelTurn7 &&
          reactUsers.length === 1 &&
          reactUsers[0] === reactUserTurn7 &&
          reactText.includes('Suite imm\u00e9diate') &&
          reactGen === false &&
          reactPending === false &&
          reactComp === reactComposer &&
          reactHints.includes('Rebound Mcp/video-of-trois') &&
          fallbackModels.length === 1 &&
          fallbackModels[0] === fallbackTurn,
        JSON.stringify({
          models: reactModels.length,
          users: reactUsers.length,
          reactText,
          reactGen,
          reactPending,
          hasComp: Boolean(reactComp),
          reactHints,
          fallbackModels: fallbackModels.length,
        })
      );
      // 71. Weekly / 7d quota must never trigger >=90% session wrap-up (Gemini Web 7d & Claude weekly banners)
      const weeklyQuotaEval = AC.resolveEffectiveUsageQuota(
        { lastTurnText: 'Step done.', usageQuota: { pct: 95, source: 'gemini_7d', detail: '7d=95% (5h=12%)' }, contextPct: 0 },
        { maxConsecutive: 0, autoWrapUpEnabled: true, autoWrapUpPct: 90 },
        2
      );
      const fiveHourQuotaEval = AC.resolveEffectiveUsageQuota(
        { lastTurnText: 'Step done.', usageQuota: { pct: 92, source: 'gemini_5h', detail: '5h=92% (7d=95%)' }, contextPct: 0 },
        { maxConsecutive: 0, autoWrapUpEnabled: true, autoWrapUpPct: 90 },
        2
      );
      const claudeWeeklyEn = AC.parseClaudeUsageWarningBanner("You've used 94% of your weekly limit.");
      const claudeWeeklyFr = AC.parseClaudeUsageWarningBanner('Vous avez utilis\u00e9 95 % de votre limite hebdomadaire.');
      const claudeWeeklyNear = AC.parseClaudeUsageWarningBanner('Approaching your weekly limit.');
      const claudeSessionStillMatches = AC.parseClaudeUsageWarningBanner("You've used 90% of your 5-hour session limit.");
      ok(
        'Weekly / 7d quota is informational only and never triggers >=90% session wrap-up (Gemini 7d & Claude weekly)',
        weeklyQuotaEval.triggered === false &&
          fiveHourQuotaEval.triggered === true &&
          fiveHourQuotaEval.source === 'gemini_5h' &&
          claudeWeeklyEn === null &&
          claudeWeeklyFr === null &&
          claudeWeeklyNear === null &&
          Boolean(claudeSessionStillMatches && claudeSessionStillMatches.matched && claudeSessionStillMatches.pct === 90) &&
          !acSrc.includes("source: 'gemini_7d', detail"),
        JSON.stringify({ weeklyQuotaEval, fiveHourQuotaEval, claudeWeeklyEn, claudeWeeklyFr, claudeWeeklyNear, claudeSessionStillMatches })
      );
      // 72. Auto-Continue Draft↔Check anti-flicker, strict user draft protection (never hijack/merge even after idle/busyFallbackMs) & custom folder icon prominence
      const busyGt72 = { connectedServers: 1, runningJobs: 1, activeCalls: 0 };
      const stDraftEarly72 = AC.classifyTurnState(
        { isGenerating: false, hasUserDraft: true, isTypingDraft: false, lastTurnText: 'Job running, check back in 30s. [REBOUND_WAIT:30s]', groundTruth: busyGt72 },
        { consecutiveCount: 0, maxConsecutive: 8, mcpBusyElapsedMs: 4000, mcpBusyFallbackMs: 18000 }
      );
      const stDraftIdleLater72 = AC.classifyTurnState(
        { isGenerating: false, hasUserDraft: true, isTypingDraft: false, lastTurnText: 'Job running, check back in 30s. [REBOUND_WAIT:30s]', groundTruth: busyGt72 },
        { consecutiveCount: 0, maxConsecutive: 8, mcpBusyElapsedMs: 22000, mcpBusyFallbackMs: 18000 }
      );
      const stDraftNoBusy72 = AC.classifyTurnState(
        { isGenerating: false, hasUserDraft: true, isTypingDraft: false, lastTurnText: 'Step 1 done. Continuing to step 2.' },
        { consecutiveCount: 0, maxConsecutive: 8 }
      );
      const stTypingStillWaits72 = AC.classifyTurnState(
        { isGenerating: false, hasUserDraft: true, isTypingDraft: true, lastTurnText: 'Job running, check back in 30s. [REBOUND_WAIT:30s]', groundTruth: busyGt72 },
        { consecutiveCount: 0, maxConsecutive: 8, mcpBusyElapsedMs: 25000, mcpBusyFallbackMs: 18000 }
      );
      ok(
        'Auto-Continue eliminates Draft/Check flicker, never hijacks idle user drafts (even past busyFallbackMs) & highlights custom folder icons',
        stDraftEarly72.state === 'composer_draft' &&
          stDraftIdleLater72.state === 'composer_draft' &&
          stDraftIdleLater72.action === 'wait' &&
          stDraftNoBusy72.state === 'composer_draft' &&
          stDraftNoBusy72.action === 'wait' &&
          stTypingStillWaits72.state === 'composer_draft' &&
          acSrc.includes("state.status !== 'mcp_busy' && state.status !== 'composer_draft' && state.status !== 'composer_attachment'") &&
          acSrc.includes('.pill-ico.custom') &&
          acSrc.includes('function getPillProjectsMeta(') &&
          contentSrc.includes('.pill-ico.custom') &&
          contentSrc.includes('function isCustomProjectIcon('),
        JSON.stringify({ stDraftEarly72, stDraftIdleLater72, stDraftNoBusy72, stTypingStillWaits72 })
      );

      // 73. submitPrompt refuses unsent user drafts under allowStaleOnly and aborts send on composer text mismatch (prevents duplicated concatenated prompts)
      const prevDoc73 = global.document;
      const prevWin73 = global.window;
      const prevEv73 = global.Event;
      const prevInEv73 = global.InputEvent;
      let test73Ok = false;
      let test73Info = {};
      try {
        global.Event = class FakeEvent73 { constructor(t, o) { this.type = t; Object.assign(this, o); } };
        global.InputEvent = class FakeInputEvent73 extends global.Event {};
        global.window = { innerWidth: 1280, innerHeight: 800 };
        const mkEl73 = (tag, opts = {}) => ({
          tagName: tag.toUpperCase(),
          isConnected: true,
          disabled: false,
          isContentEditable: Boolean(opts.editable),
          className: opts.className || '',
          textContent: opts.text || '',
          innerText: opts.text || '',
          attrs: Object.assign({}, opts.attrs || {}),
          parentElement: opts.parent || null,
          classList: { contains: () => false },
          getAttribute(k) { return Object.prototype.hasOwnProperty.call(this.attrs, k) ? this.attrs[k] : null; },
          getBoundingClientRect: () => ({ left: 10, top: 10, width: 120, height: 32 }),
          getClientRects: () => [{ left: 10, top: 10, width: 120, height: 32 }],
          closest: () => null,
          querySelector: () => null,
          querySelectorAll: () => [],
          focus() {},
          dispatchEvent() { return true; },
          replaceChildren() {
            if (!opts.stickyPrefix) {
              this.textContent = '';
              this.innerText = '';
            }
          },
          appendChild(ch) {
            this.textContent = (this.textContent ? this.textContent + '\n' : '') + (ch.textContent || '');
            this.innerText = this.textContent;
          },
          click() { if (opts.onClick) opts.onClick(); },
        });
        const gemini73 = AC.getAdapterForHost('gemini.google.com');
        // Case A: unsent user draft in composer -> allowStaleOnly blocks send without touching composer
        let clicksA = 0;
        const compA = mkEl73('div', { editable: true, className: 'ql-editor', text: 'Mon brouillon important', attrs: { contenteditable: 'true', role: 'textbox' } });
        const sendA = mkEl73('button', { className: 'send-button', attrs: { 'aria-label': 'Send message' }, onClick: () => { clicksA += 1; } });
        const docA = {
          hidden: false,
          createElement: tag => mkEl73(tag),
          querySelectorAll: sel => (sel.includes('.ql-editor') ? [compA] : sel.includes('button.send-button') ? [sendA] : []),
        };
        global.document = docA;
        const resA = await gemini73.submitPrompt(docA, 'Continue (relance auto #1)', { allowNonEmpty: true, allowStaleOnly: true, lastSubmittedPrompt: '' });

        // Case B: stale auto-continue text left in composer where DOM refuses to clear -> pre-send mismatch guard aborts click
        let clicksB = 0;
        const compB = mkEl73('div', { editable: true, stickyPrefix: true, className: 'ql-editor', text: 'Continue (relance auto #1)', attrs: { contenteditable: 'true', role: 'textbox' } });
        const sendB = mkEl73('button', { className: 'send-button', attrs: { 'aria-label': 'Send message' }, onClick: () => { clicksB += 1; } });
        const docB = {
          hidden: false,
          createElement: tag => mkEl73(tag),
          querySelectorAll: sel => (sel.includes('.ql-editor') ? [compB] : sel.includes('button.send-button') ? [sendB] : []),
        };
        global.document = docB;
        const resB = await gemini73.submitPrompt(docB, 'Continue (relance auto #2)', { allowNonEmpty: true, allowStaleOnly: true, lastSubmittedPrompt: 'Continue (relance auto #1)' });

        test73Info = { resA, clicksA, compAText: compA.textContent, resB, clicksB };
        test73Ok = Boolean(
          resA && resA.ok === false && resA.hasUserDraft === true && clicksA === 0 && compA.textContent === 'Mon brouillon important' &&
          resB && resB.ok === false && /mismatch/i.test(String(resB.reason || '')) && clicksB === 0 &&
          !acSrc.includes('mergePromptWithComposerDraft(basePrompt, rawComposerDraft')
        );
      } finally {
        if (prevDoc73 === undefined) delete global.document; else global.document = prevDoc73;
        if (prevWin73 === undefined) delete global.window; else global.window = prevWin73;
        if (prevEv73 === undefined) delete global.Event; else global.Event = prevEv73;
        if (prevInEv73 === undefined) delete global.InputEvent; else global.InputEvent = prevInEv73;
      }
      ok(
        'Auto-Continue never merges user drafts into automated sends and aborts submitPrompt on composer text mismatch',
        test73Ok,
        JSON.stringify(test73Info)
      );

      // 74. Strict 90%+ auto wrap-up enforcement (overrides buttons/customPrompt/code-fence, stops after 1 wrap-up turn, hard-stops at >=98% or model downgrade, syncs across tabs)
      const q92Snap = {
        isGenerating: false,
        hasContinueButton: true,
        hasConfirmButton: true,
        lastTurnText: '\u00c9tape 3 termin\u00e9e.\n```js\nconst unfinished = 1;',
        usageQuota: { pct: 92, source: 'gemini_5h', detail: '5h=92% (7d=10%)' },
        contextPct: 92,
      };
      const stWrapOverridesBtn = AC.classifyTurnState(
        q92Snap,
        { consecutiveCount: 1, maxConsecutive: 8, autoWrapUpEnabled: true, autoWrapUpPct: 90, sessionWrapUpSent: false }
      );
      const stWrapStopsNextTurn = AC.classifyTurnState(
        { isGenerating: false, lastTurnText: 'Checkpoint sauvegard\u00e9, je continue si tu veux.', usageQuota: { pct: 93, source: 'gemini_5h' }, contextPct: 93 },
        { consecutiveCount: 2, maxConsecutive: 8, autoWrapUpEnabled: true, autoWrapUpPct: 90, sessionWrapUpSent: true }
      );
      const stExhausted99 = AC.classifyTurnState(
        { isGenerating: false, lastTurnText: '\u00c9tape suivante en cours.', usageQuota: { pct: 99, source: 'gemini_5h' }, contextPct: 99 },
        { consecutiveCount: 1, maxConsecutive: 8, autoWrapUpEnabled: true, autoWrapUpPct: 90, sessionWrapUpSent: false }
      );
      const stDowngradeBanner = AC.classifyTurnState(
        {
          isGenerating: false,
          lastTurnText: '\u00c9tape 1 termin\u00e9e.',
          modelDowngrade: AC.parseModelDowngradeBanner("You've reached your limit. Switching you to Gemini Flash to continue."),
        },
        { consecutiveCount: 1, maxConsecutive: 8, autoWrapUpEnabled: true, autoWrapUpPct: 90 }
      );
      const promptWrapOverCustomAndFence = AC.buildContinuationPrompt(
        q92Snap,
        { maxConsecutive: 8, autoWrapUpEnabled: true, autoWrapUpPct: 90, customPrompt: 'My custom continue prompt' },
        2
      );
      const ratioOver100 = AC.parseGeminiUsageResponse(
        `)]}'\n\n99\n${JSON.stringify([['wrb.fr', 'jSf9Qc', JSON.stringify([null, [[0, 1.05, 1, [[1797400000]]]]]), null, null, null, 'generic']])}`
      );
      ok(
        'Auto wrap-up 90%+ overrides continue/confirm/customPrompt/unclosed fence, stops after 1 wrap-up turn, hard-stops at >=98% or model downgrade, and parses >100% ratios',
        stWrapOverridesBtn.state === 'needs_wrap_up' &&
          stWrapOverridesBtn.action === 'send_prompt' &&
          stWrapOverridesBtn.isWrapUp === true &&
          stWrapStopsNextTurn.state === 'wrap_up_done' &&
          stWrapStopsNextTurn.action === 'stop' &&
          stExhausted99.state === 'quota_exhausted' &&
          stExhausted99.action === 'stop' &&
          stDowngradeBanner.state === 'model_downgraded' &&
          stDowngradeBanner.action === 'stop' &&
          /Cl\u00f4ture auto de session.*quota Gemini 5h 92% >= 90%/i.test(promptWrapOverCustomAndFence) &&
          !promptWrapOverCustomAndFence.includes('My custom continue prompt') &&
          Boolean(ratioOver100 && ratioOver100.pct5h === 105) &&
          acSrc.includes('state.sessionWrapUpSent = true') &&
          acSrc.includes('pollGeminiUsage(false)') &&
          acSrc.includes("window.addEventListener('storage', onWindowStorage)"),
        JSON.stringify({ stWrapOverridesBtn, stWrapStopsNextTurn, stExhausted99, stDowngradeBanner, promptWrapOverCustomAndFence, ratioOver100 })
      );

      // 75. Protocol tags rendered inside DOM <code>/<pre> or mentioned in prose ("sans [REBOUND_DONE]") never trigger false Done
      const proseSansDone = 'Verrou sessionWrapUpSent : stoppe m\u00eame sans [REBOUND_DONE].\nEnvoie continue pour que j\'applique le correctif et publie.';
      const domCodeEl = {
        tagName: 'CODE',
        textContent: '[REBOUND_DONE]',
        replaceWith(txt) { this._replaced = txt; this.textContent = txt; },
      };
      const fakeDomTurn = {
        tagName: 'DIV',
        _code: domCodeEl,
        cloneNode() {
          const codeClone = {
            tagName: 'CODE',
            textContent: '[REBOUND_DONE]',
            replaceWith(txt) { this.textContent = txt; },
          };
          return {
            querySelectorAll(sel) {
              if (sel === 'code') return [codeClone];
              return [];
            },
            get textContent() {
              return `Verrou sessionWrapUpSent : stoppe m\u00eame sans ${codeClone.textContent}.\nEnvoie continue pour la suite.`;
            },
          };
        },
      };
      const gem75 = AC.getAdapterForHost('gemini.google.com');
      const extractedDom75 = gem75 ? gem75.extractTurnText(fakeDomTurn) : '';
      const stProseSans75 = AC.classifyTurnState(
        { isGenerating: false, lastTurnText: proseSansDone },
        { consecutiveCount: 0, maxConsecutive: 8 }
      );
      const stDomCode75 = AC.classifyTurnState(
        { isGenerating: false, lastTurnText: extractedDom75 },
        { consecutiveCount: 0, maxConsecutive: 8 }
      );
      const stRealDone75 = AC.classifyTurnState(
        { isGenerating: false, lastTurnText: 'Tout est v\u00e9rifi\u00e9 et publi\u00e9.\n[REBOUND_DONE]' },
        { consecutiveCount: 0, maxConsecutive: 8 }
      );
      ok(
        'DOM <code>/<pre> protocol tags and prose meta-mentions ("sans [REBOUND_DONE]") never cause false Done while real [REBOUND_DONE] still stops',
        extractedDom75.includes('`[REBOUND_DONE]`') &&
          AC.hasExplicitDoneTag(proseSansDone) === false &&
          AC.hasExplicitDoneTag(extractedDom75) === false &&
          AC.hasExplicitDoneTag('Tout est fini.\n[REBOUND_DONE]') === true &&
          stProseSans75.action === 'send_prompt' &&
          stDomCode75.action === 'send_prompt' &&
          stRealDone75.state === 'done' &&
          stRealDone75.action === 'stop',
        JSON.stringify({ extractedDom75, stProseSans75, stDomCode75, stRealDone75 })
      );

      // 76. React/Base UI Gemini Web: empty composer placeholder never triggers Draft, bullet/chrome MCP connecting lines stay mcp_connecting, and duplicate-send guard is wired
      const phComp76 = {
        tagName: 'DIV',
        innerText: 'Ask Gemini',
        textContent: 'Ask Gemini',
        getAttribute(k) { return k === 'aria-placeholder' ? 'Ask Gemini' : null; },
      };
      const realComp76 = {
        tagName: 'DIV',
        innerText: 'Fix the bug',
        textContent: 'Fix the bug',
        getAttribute(k) { return k === 'aria-placeholder' ? 'Ask Gemini' : null; },
      };
      ok(
        'Gemini React UI ignores empty-composer placeholders in getEditableText, detects bullet/Answer-now MCP connecting turns, and guards duplicate sends',
        AC.getEditableText(phComp76) === '' &&
          AC.getEditableText(realComp76) === 'Fix the bug' &&
          AC.isMcpConnectingText('\u2022\u2022\u2022 Connecting to Rebound Mcp/projets\nAnswer now') === true &&
          AC.isMcpConnectingText('Gemini\nConnecting to Rebound Mcp/projets') === true &&
          AC.isMcpConnectingText('Connecting to Rebound Mcp/projets\nAll done now.') === false &&
          acSrc.includes('Waiting for model response (prompt already sent)...') &&
          acSrc.includes('[aria-label^="You (turn"]'),
        JSON.stringify({
          ph: AC.getEditableText(phComp76),
          real: AC.getEditableText(realComp76),
          conn1: AC.isMcpConnectingText('\u2022\u2022\u2022 Connecting to Rebound Mcp/projets\nAnswer now'),
        })
      );

      // 77. Redesigned Draft detection (v3.46.3): positive-evidence attachments, Send-state ground truth, bounded zone/composer, stale auto-prompts, & Ignore-and-continue escape hatch
      const prevDoc77 = global.document;
      const prevWin77 = global.window;
      let test77Ok = false;
      let test77Info = {};
      try {
        global.window = { innerWidth: 1280, innerHeight: 900, getComputedStyle: () => ({ display: 'flex', visibility: 'visible', opacity: '1' }) };
        const gem77 = AC.getAdapterForHost('gemini.google.com');
        const mkNode77 = (tag, opts = {}) => {
          const n = {
            tagName: tag.toUpperCase(),
            isConnected: true,
            className: opts.className || '',
            textContent: opts.text || '',
            innerText: opts.text || '',
            parentElement: opts.parent || null,
            attrs: Object.assign({}, opts.attrs || {}),
            classList: { contains: c => String(opts.className || '').split(/\s+/).includes(c) },
            getAttribute(k) { return Object.prototype.hasOwnProperty.call(this.attrs, k) ? this.attrs[k] : null; },
            hasAttribute(k) { return Object.prototype.hasOwnProperty.call(this.attrs, k); },
            getBoundingClientRect: () => ({ left: 10, top: opts.top ?? 780, width: opts.w ?? 120, height: opts.h ?? 36, bottom: (opts.top ?? 780) + (opts.h ?? 36) }),
            getClientRects: () => [{ width: opts.w ?? 120, height: opts.h ?? 36 }],
            closest(sel) {
              let cur = this;
              while (cur) {
                if (cur._matches && cur._matches(sel)) return cur;
                cur = cur.parentElement;
              }
              return null;
            },
            contains(ch) {
              let cur = ch;
              while (cur) {
                if (cur === this) return true;
                cur = cur.parentElement;
              }
              return false;
            },
            querySelector: sel => (opts.qs ? opts.qs(sel) : null),
            querySelectorAll: sel => (opts.qsa ? opts.qsa(sel) : []),
            _matches: opts.matches || (() => false),
          };
          return n;
        };

        // 77a. Positive-evidence attachment inspection: UI tool buttons/text inside file-chip wrapper never cause false Draft; real chip with filename or progress bar does
        const toolsBtn77 = mkNode77('button', { text: 'Upload and tools', attrs: { 'aria-label': 'Upload and tools' } });
        const canvasBtn77 = mkNode77('button', { text: 'Canvas', attrs: { 'aria-label': 'Canvas' } });
        const fakeChip77 = mkNode77('div', {
          className: 'file-chip-tray',
          text: 'Canvas Tools Deep Research',
          qsa: sel => (sel === 'button' ? [toolsBtn77, canvasBtn77] : []),
        });
        const realFileChip77 = mkNode77('div', {
          className: 'file-chip-item',
          text: 'screenshot-01.png 240 KB',
          qsa: () => [],
        });
        const progressEl77 = mkNode77('div', { attrs: { role: 'progressbar' }, w: 40, h: 6 });
        const uploadingChip77 = mkNode77('div', {
          className: 'file-preview-card',
          text: 'Uploading',
          qsa: sel => (sel.includes('progressbar') ? [progressEl77] : []),
        });
        const makeZoneDoc77 = (chips, opts = {}) => {
          const zone = mkNode77('input-container', {
            className: 'input-area-container',
            h: opts.zoneH ?? 90,
            matches: sel => sel.includes('input-container'),
            qsa: sel => {
              if (sel === '[class*="file-chip"]' || sel === '[class*="file-preview"]') return chips;
              if (opts.micBtn && sel.includes('Microphone')) return [opts.micBtn];
              if (opts.disabledSend && sel.includes('[disabled]')) return [opts.disabledSend];
              return [];
            },
          });
          const comp = mkNode77('div', {
            className: 'ql-editor',
            text: opts.compText || '',
            attrs: Object.assign({ contenteditable: 'true', role: 'textbox', 'aria-label': 'Enter a prompt for Gemini' }, opts.compAttrs || {}),
            parent: zone,
          });
          return {
            hidden: false,
            querySelectorAll: sel => {
              if (sel.includes('.ql-editor') || sel.includes('contenteditable')) return [comp];
              if (opts.enabledSend && sel.includes('button.send-button:not([disabled])')) return [opts.enabledSend];
              return [];
            },
          };
        };
        const fakeToolsAtt = gem77.inspectComposerAttachment(makeZoneDoc77([fakeChip77]));
        const realFileAtt = gem77.inspectComposerAttachment(makeZoneDoc77([realFileChip77]));
        const uploadingAtt = gem77.inspectComposerAttachment(makeZoneDoc77([uploadingChip77]));

        // 77b. getEditableText: invisible Unicode, data-empty, localized/model placeholders vs real text
        const phPrompt77 = mkNode77('div', { text: '\u200bEnter a prompt for Gemini\ufeff', attrs: { 'aria-label': 'Enter a prompt for Gemini' } });
        const phModel77 = mkNode77('div', { text: 'Ask Gemini 2.5 Pro', attrs: { 'data-empty': 'true' } });
        const realPrompt77 = mkNode77('div', { text: 'Corrige ce bug maintenant' });

        // 77c. isStaleAutoContinueText: unclosed-fence, attach follow-up, harness, @Rebound prefix, autoInjectedPrompts pool, & concatenated duplicates
        const staleFence77 = AC.isStaleAutoContinueText('Continue exactement l\u00e0 o\u00f9 tu t\u2019es arr\u00eat\u00e9 pour terminer le bloc.');
        const staleAttach77 = AC.isStaleAutoContinueText('Rebound Auto a joint directement dans cette conversation : a.png.');
        const staleCustom77 = AC.isStaleAutoContinueText('Custom auto prompt XYZ', '', '', ['Custom auto prompt XYZ']);
        const staleDup77 = AC.isStaleAutoContinueText(`${AC.buildContinuationPrompt({ lastTurnText: 'Etape 1 terminee, je continue la suite.' }, {}, 1)}\n\n${AC.buildContinuationPrompt({ lastTurnText: 'Etape 1 terminee, je continue la suite.' }, {}, 2)}`);
        const realUser77 = AC.isStaleAutoContinueText('Ne fais pas ca, change plutot la couleur', '', '', ['Custom auto prompt XYZ']);

        // 77d. inspectComposerDraft: Send-state cross-check suppresses phantom text when Mic-only/disabled & not typing,
        // preserves when typing or Send enabled, suppresses post-submit residual, and honors dismissedDraftSig
        const micBtn77 = mkNode77('button', { attrs: { 'aria-label': 'Use microphone' } });
        const enabledSend77 = mkNode77('button', { className: 'send-button', attrs: { 'aria-label': 'Send message' } });
        const phantomDoc77 = makeZoneDoc77([], { compText: 'Some unknown localized placeholder', micBtn: micBtn77 });
        const phantomInspect = AC.inspectComposerDraft(phantomDoc77, gem77, { now: 10000, lastComposerInputAt: 0 });
        const typingInspect = AC.inspectComposerDraft(phantomDoc77, gem77, { now: 10000, lastComposerInputAt: 9500 });

        const realDraftDoc77 = makeZoneDoc77([], { compText: 'Mon vrai brouillon', enabledSend: enabledSend77 });
        const realDraftInspect = AC.inspectComposerDraft(realDraftDoc77, gem77, { now: 10000 });
        const residualInspect = AC.inspectComposerDraft(realDraftDoc77, gem77, {
          now: 10000,
          lastUserSubmitAt: 7000,
          lastUserSubmittedText: 'Mon vrai brouillon',
        });
        const dismissedInspect = AC.inspectComposerDraft(realDraftDoc77, gem77, {
          now: 10000,
          dismissedDraftSig: realDraftInspect.signature,
        });
        const uploadWhileDisabledDoc77 = makeZoneDoc77([uploadingChip77], { micBtn: micBtn77 });
        const uploadInspect = AC.inspectComposerDraft(uploadWhileDisabledDoc77, gem77, { now: 10000 });

        test77Info = {
          fakeToolsAtt,
          realFileAtt,
          uploadingAtt,
          phPrompt: AC.getEditableText(phPrompt77),
          phModel: AC.getEditableText(phModel77),
          realPrompt: AC.getEditableText(realPrompt77),
          staleFence77,
          staleAttach77,
          staleCustom77,
          staleDup77,
          realUser77,
          phantomInspect,
          typingInspect,
          realDraftInspect,
          residualInspect,
          dismissedInspect,
          uploadInspect,
        };
        test77Ok = Boolean(
          fakeToolsAtt.attached === false &&
          realFileAtt.attached === true && realFileAtt.source === 'attachment_chip' &&
          uploadingAtt.attached === true && uploadingAtt.source === 'upload_progress' &&
          AC.getEditableText(phPrompt77) === '' &&
          AC.getEditableText(phModel77) === '' &&
          AC.getEditableText(realPrompt77) === 'Corrige ce bug maintenant' &&
          staleFence77 === true &&
          staleAttach77 === true &&
          staleCustom77 === true &&
          staleDup77 === true &&
          realUser77 === false &&
          phantomInspect.hasDraft === false && phantomInspect.suppressedReason === 'send_disabled_phantom' &&
          typingInspect.hasDraft === true && typingInspect.isTyping === true &&
          realDraftInspect.hasDraft === true && realDraftInspect.kind === 'text' && realDraftInspect.sendState === 'enabled' &&
          residualInspect.hasDraft === false && residualInspect.suppressedReason === 'post_submit_residual' &&
          dismissedInspect.hasDraft === false && dismissedInspect.suppressedReason === 'user_dismissed' &&
          uploadInspect.hasDraft === true && uploadInspect.kind === 'attachment' &&
          acSrc.includes('Ignore & continue') &&
          acSrc.includes('let actAfterSettleRunning = false;') &&
          acSrc.includes('function recordAutoInjectedPrompt(')
        );
      } finally {
        if (prevDoc77 === undefined) delete global.document; else global.document = prevDoc77;
        if (prevWin77 === undefined) delete global.window; else global.window = prevWin77;
      }
      ok(
        'Redesigned Draft engine (v3.46.3) uses positive attachment evidence, Send-state ground truth, full stale-prompt tracking, and Ignore & continue escape hatch',
        test77Ok,
        JSON.stringify(test77Info)
      );

      // 78. Gemini React / Base UI (v3.46.3): detects ↪ Yes follow-up pill, detects icon-only blue ↑ Send button inside composer zone, avoids double-paste in cdpInsertFresh, and recognizes inline-concatenated stale auto prompts
      const prevDoc78 = global.document;
      const prevWin78 = global.window;
      let test78Ok = false;
      let test78Info = {};
      try {
        global.window = { innerWidth: 1280, innerHeight: 800 };
        const gem78 = AC.getAdapterForHost('gemini.google.com');
        const mkNode78 = (tag, opts = {}) => {
          const attrs = Object.assign({}, opts.attrs || {});
          const n = {
            tagName: String(tag || 'DIV').toUpperCase(),
            isConnected: true,
            disabled: Boolean(opts.disabled),
            className: opts.className || '',
            classList: { contains: c => String(opts.className || '').split(/\s+/).includes(c) },
            textContent: opts.text || '',
            parentElement: opts.parent || null,
            nextElementSibling: opts.nextSibling || null,
            previousElementSibling: opts.prevSibling || null,
            getAttribute: k => (Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null),
            hasAttribute: k => Object.prototype.hasOwnProperty.call(attrs, k),
            getBoundingClientRect: () => ({
              width: opts.w ?? 36,
              height: opts.h ?? 36,
              left: opts.left ?? 900,
              right: (opts.left ?? 900) + (opts.w ?? 36),
              top: opts.top ?? 720,
              bottom: (opts.top ?? 720) + (opts.h ?? 36),
            }),
            getClientRects: () => [{}],
            closest: sel => {
              let cur = n;
              while (cur) {
                if (cur._matches && cur._matches(sel)) return cur;
                cur = cur.parentElement;
              }
              return null;
            },
            contains: child => {
              let cur = child;
              while (cur) {
                if (cur === n) return true;
                cur = cur.parentElement;
              }
              return false;
            },
            compareDocumentPosition: other => (opts.afterSet && opts.afterSet.has(other) ? 4 : 0),
            cloneNode: () => {
              const cl = {
                textContent: opts.cloneText !== undefined ? opts.cloneText : (opts.text || ''),
                querySelectorAll: () => [],
              };
              return cl;
            },
            querySelector: sel => (opts.qs ? opts.qs(sel) : null),
            querySelectorAll: sel => (opts.qsa ? opts.qsa(sel) : []),
            _matches: opts.matches || (() => false),
          };
          return n;
        };

        // 78a. Follow-up pill "↪ Yes" rendered as sibling right after Gemini (turn 4)
        const yesPill78 = mkNode78('button', {
          text: '\u21aa Yes',
          cloneText: '\u21aa Yes',
          parent: mkNode78('div', { qsa: () => [] }),
        });
        const followRow78 = mkNode78('div', {
          qsa: sel => (sel.includes('button') ? [yesPill78] : []),
        });
        const lastTurn78 = mkNode78('div', {
          attrs: { 'aria-label': 'Gemini (turn 4)' },
          nextSibling: followRow78,
          afterSet: new Set([yesPill78]),
          qsa: () => [],
        });
        const docYes78 = {
          hidden: false,
          querySelectorAll: sel => {
            if (sel === '[aria-label]') return [lastTurn78];
            return [];
          },
        };
        const foundYes78 = gem78.findConfirmButton(docYes78);

        // 78b. React/Base UI composer with [+], [Expand], [Neon High v], [Mic], and icon-only blue ↑ Send button
        const svgStub78 = { tagName: 'SVG' };
        const plusBtn78 = mkNode78('button', {
          left: 446, top: 730,
          attrs: { 'aria-label': 'Open input menu to select tools and upload types', 'aria-haspopup': 'menu' },
          qs: () => svgStub78,
        });
        const expandBtn78 = mkNode78('button', {
          left: 1030, top: 650,
          attrs: { 'aria-label': 'Expand composer' },
          qs: () => svgStub78,
        });
        const modelBtn78 = mkNode78('button', {
          left: 919, top: 730,
          text: 'Neon High',
          attrs: { 'aria-label': 'Selected model: Neon High', 'aria-haspopup': 'listbox' },
          qs: () => svgStub78,
        });
        const micBtn78 = mkNode78('button', {
          left: 995, top: 730,
          attrs: { 'aria-label': 'Use microphone' },
          qs: () => svgStub78,
        });
        const blueUpSend78 = mkNode78('button', {
          left: 1042, top: 730,
          text: '',
          attrs: {},
          qs: sel => (sel.includes('svg') ? svgStub78 : null),
        });
        const zone78 = mkNode78('div', {
          h: 120,
          matches: sel => sel.includes('.input-area'),
          qsa: sel => (sel.includes('button:not([disabled])') ? [plusBtn78, expandBtn78, modelBtn78, micBtn78, blueUpSend78] : []),
        });
        const comp78 = mkNode78('div', {
          text: 'Continue (relance auto #1) : suite.',
          attrs: { contenteditable: 'true', role: 'textbox', 'aria-label': 'Ask Gemini' },
          parent: zone78,
        });
        const docSend78 = {
          hidden: false,
          querySelectorAll: sel => {
            if (sel.includes('contenteditable') || sel.includes('Ask')) return [comp78];
            return [];
          },
        };
        const foundSend78 = gem78.findSendButton(docSend78);
        const sendState78 = gem78.getComposerSendState(docSend78);

        // 78c. Inline-concatenated stale auto prompt (zero blank line between copy #1 and #2)
        const inlineConcatStale78 = AC.isStaleAutoContinueText(
          `${AC.buildContinuationPrompt({ lastTurnText: 'Etape 1 terminee, je continue la suite.' }, {}, 1)}${AC.buildContinuationPrompt({ lastTurnText: 'Etape 1 terminee, je continue la suite.' }, {}, 1)}`
        );
        // 78d. cdpInsertFresh must NOT call composer.replaceChildren() before CDP_INSERT_TEXT
        const cdpFreshStart = acSrc.indexOf('const cdpInsertFresh = async () => {');
        const cdpFreshEnd = acSrc.indexOf('// On React/Lexical composers', cdpFreshStart);
        const cdpFreshBlock = cdpFreshStart >= 0 && cdpFreshEnd > cdpFreshStart
          ? acSrc.slice(cdpFreshStart, cdpFreshEnd).replace(/\/\/[^\n]*/g, '')
          : 'MISSING_BLOCK';
        const noReplaceChildrenBeforeCdp = cdpFreshBlock !== 'MISSING_BLOCK' && !cdpFreshBlock.includes('replaceChildren');

        test78Info = {
          foundYes: foundYes78 === yesPill78,
          foundSend: foundSend78 === blueUpSend78,
          sendState78,
          inlineConcatStale78,
          noReplaceChildrenBeforeCdp,
        };
        test78Ok = Boolean(
          foundYes78 === yesPill78 &&
          foundSend78 === blueUpSend78 &&
          sendState78 === 'enabled' &&
          inlineConcatStale78 === true &&
          noReplaceChildrenBeforeCdp === true
        );
      } finally {
        if (prevDoc78 === undefined) delete global.document; else global.document = prevDoc78;
        if (prevWin78 === undefined) delete global.window; else global.window = prevWin78;
      }
      ok(
        'Gemini React/Base UI (v3.46.3): detects ↪ Yes follow-up pill, icon-only blue ↑ Send button, inline-concatenated stale prompt, and avoids Lexical replaceChildren double-paste',
        test78Ok,
        JSON.stringify(test78Info)
      );
    }

    // 79. Gemini React/Lexical (v3.46.4): single-shot CDP_INSERT_TEXT (never 2x/3x), #gm-neon-dock-wrap isolation, and single-newline stale duplicate
    {
      const gem79 = AC.getAdapterForHost('gemini.google.com');
      let test79Ok = false;
      let test79Info = {};
      const prevDoc79 = global.document;
      const prevWin79 = global.window;
      try {
        const cdpCalls79 = [];
        let compText79 = '';
        let sendReadyAt79 = 0;
        let replaceChildrenCalls79 = 0;
        let execInsertCalls79 = 0;
        const svgStub79 = { tagName: 'SVG' };
        const mkNode79 = (tag, opts = {}) => {
          const attrs = Object.assign({}, opts.attrs || {});
          const n = {
            tagName: String(tag || 'DIV').toUpperCase(),
            isConnected: true,
            disabled: Boolean(opts.disabled),
            isContentEditable: Boolean(opts.isContentEditable),
            get textContent() { return opts.getText ? opts.getText() : (opts.text || ''); },
            get innerText() { return opts.getText ? opts.getText() : (opts.text || ''); },
            className: opts.className || '',
            classList: { contains: c => (opts.classes || []).includes(c) },
            parentElement: opts.parent || null,
            nextElementSibling: null,
            previousElementSibling: null,
            getAttribute: k => (Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null),
            hasAttribute: k => Object.prototype.hasOwnProperty.call(attrs, k),
            getBoundingClientRect: () => ({
              left: opts.left || 0,
              top: opts.top || 0,
              right: (opts.left || 0) + (opts.w || 40),
              bottom: (opts.top || 0) + (opts.h || 32),
              width: opts.w || 40,
              height: opts.h || 32,
            }),
            getClientRects: () => [{}],
            closest: sel => {
              let cur = n;
              while (cur) {
                if (cur._matches && cur._matches(sel)) return cur;
                cur = cur.parentElement;
              }
              return null;
            },
            contains: child => {
              let cur = child;
              while (cur) {
                if (cur === n) return true;
                cur = cur.parentElement;
              }
              return false;
            },
            focus: () => { global.document.activeElement = n; },
            click: () => { if (opts.onClick) opts.onClick(); },
            replaceChildren: () => { replaceChildrenCalls79 += 1; compText79 = ''; },
            dispatchEvent: () => true,
            cloneNode: () => ({ textContent: n.textContent, querySelectorAll: () => [] }),
            querySelector: sel => (opts.qs ? opts.qs(sel) : null),
            querySelectorAll: sel => (opts.qsa ? opts.qsa(sel) : []),
            _matches: opts.matches || (() => false),
          };
          return n;
        };

        const dockWrap79 = mkNode79('div', {
          matches: sel => sel.includes('#gm-neon-dock-wrap'),
        });
        const dockResyncBtn79 = mkNode79('button', {
          left: 1050, top: 700,
          text: '',
          parent: dockWrap79,
          attrs: { 'aria-label': 'Resync models' },
          qs: sel => (sel.includes('svg') ? svgStub79 : null),
        });
        const dockYesLike79 = mkNode79('button', {
          left: 520, top: 700,
          text: 'Yes',
          parent: dockWrap79,
        });
        let submitted79 = false;
        const realSendBtn79 = mkNode79('button', {
          left: 1042, top: 760,
          text: '',
          attrs: {},
          qs: sel => (sel.includes('svg') ? svgStub79 : null),
          onClick: () => { submitted79 = true; compText79 = ''; },
        });
        const zone79 = mkNode79('div', {
          h: 140,
          matches: sel => sel.includes('.input-area'),
          qsa: sel => {
            if (sel.includes('button:not([disabled])')) {
              const list = [dockResyncBtn79, dockYesLike79];
              if (sendReadyAt79 > 0 && Date.now() >= sendReadyAt79) list.push(realSendBtn79);
              return list;
            }
            return [];
          },
        });
        const comp79 = mkNode79('div', {
          isContentEditable: true,
          getText: () => compText79,
          attrs: { contenteditable: 'true', role: 'textbox', 'aria-label': 'Ask Gemini', 'data-lexical-editor': 'true' },
          parent: zone79,
        });
        global.document = {
          hidden: false,
          activeElement: null,
          execCommand: cmd => {
            if (cmd === 'insertText') execInsertCalls79 += 1;
            return false;
          },
          createRange: () => ({ selectNodeContents: () => {} }),
          querySelectorAll: sel => {
            if (sel.includes('contenteditable') || sel.includes('Ask')) return [comp79];
            return [];
          },
        };
        global.window = {
          innerWidth: 1280,
          innerHeight: 900,
          getSelection: () => ({ removeAllRanges: () => {}, addRange: () => {} }),
          __reboundCdpSend: async msg => {
            cdpCalls79.push(msg.type);
            if (msg.type === 'CDP_INSERT_TEXT') {
              compText79 += msg.text;
              // Simulate Lexical taking 420ms to mount the blue Send button (past the old 350ms retry mark)
              sendReadyAt79 = Date.now() + 420;
            }
            return { ok: true };
          },
        };

        // Before sendReadyAt79, findSendButton must NOT pick dockResyncBtn79 inside #gm-neon-dock-wrap
        const dockIgnoredBefore79 = gem79.findSendButton(global.document) === null;
        const res79 = await gem79.submitPrompt(global.document, 'Continue (relance auto #1) : termine la suite.', {
          allowNonEmpty: true,
          allowStaleOnly: true,
        });
        const insertCount79 = cdpCalls79.filter(t => t === 'CDP_INSERT_TEXT').length;
        const singleNewlineStale79 = AC.isStaleAutoContinueText(
          `${AC.buildContinuationPrompt({ lastTurnText: 'Etape 1 terminee, je continue la suite.' }, {}, 1)}\n${AC.buildContinuationPrompt({ lastTurnText: 'Etape 1 terminee, je continue la suite.' }, {}, 1)}`
        );
        const dockYesIgnored79 = gem79.findConfirmButton(global.document) === null;

        test79Info = {
          ok: res79 && res79.ok,
          submitted79,
          insertCount79,
          replaceChildrenCalls79,
          execInsertCalls79,
          dockIgnoredBefore79,
          dockYesIgnored79,
          singleNewlineStale79,
          cdpCalls79,
        };
        test79Ok = Boolean(
          res79 &&
          res79.ok &&
          submitted79 &&
          insertCount79 === 1 &&
          replaceChildrenCalls79 === 0 &&
          execInsertCalls79 === 0 &&
          dockIgnoredBefore79 &&
          dockYesIgnored79 &&
          singleNewlineStale79
        );
      } finally {
        if (prevDoc79 === undefined) delete global.document; else global.document = prevDoc79;
        if (prevWin79 === undefined) delete global.window; else global.window = prevWin79;
      }
      ok(
        'Gemini React/Lexical (v3.46.4): single-shot CDP_INSERT_TEXT (no 2x/3x duplicate), zero replaceChildren/execCommand, #gm-neon-dock-wrap isolated, single-newline stale duplicate recognized',
        test79Ok,
        JSON.stringify(test79Info)
      );
    }

    // 80. Draft Queue (Enter while streaming), Pill Send button & opt-in idle draft auto-send (v3.46.5)
    {
      const acSrc80 = fs.readFileSync(path.join(EXT_DIR, 'autocontinue.js'), 'utf8');
      const dInfo80 = { hasDraft: true, kind: 'text', isTyping: false, text: 'lance des recherches', preview: 'lance des recherches', signature: 'txt:deadbeef' };
      const dTyping80 = Object.assign({}, dInfo80, { isTyping: true });
      const dAtt80 = { hasDraft: true, kind: 'attachment', isTyping: false, text: '', preview: 'img.png', signature: 'att:1234' };
      const dEmpty80 = { hasDraft: false, kind: 'none', isTyping: false, text: '', preview: '', signature: '' };

      const qWaitGen = AC.resolveQueuedDraftAction(dInfo80, { queuedDraftSig: 'txt:deadbeef', isGenerating: true });
      const qWaitTyping = AC.resolveQueuedDraftAction(dTyping80, { queuedDraftSig: 'txt:deadbeef', isGenerating: false });
      const qSend = AC.resolveQueuedDraftAction(dInfo80, { queuedDraftSig: 'txt:deadbeef', isGenerating: false, pendingUserTurn: false });
      const qEdited = AC.resolveQueuedDraftAction(dInfo80, { queuedDraftSig: 'txt:old11111', isGenerating: false });
      const qCleared = AC.resolveQueuedDraftAction(dEmpty80, { queuedDraftSig: 'txt:deadbeef', isGenerating: false });
      const qAttach = AC.resolveQueuedDraftAction(dAtt80, { queuedDraftSig: 'txt:deadbeef', isGenerating: false });

      const idleOff = AC.resolveQueuedDraftAction(dInfo80, { autoSendIdleDraft: false, now: 10000 });
      const idleTyping = AC.resolveQueuedDraftAction(dTyping80, { autoSendIdleDraft: true, now: 10000 });
      const idleStart = AC.resolveQueuedDraftAction(dInfo80, { autoSendIdleDraft: true, composerFocused: true, idleDraftSince: 0, idleDraftDelaySec: 10, now: 10000 });
      const idleMid = AC.resolveQueuedDraftAction(dInfo80, { autoSendIdleDraft: true, composerFocused: true, idleDraftSince: 10000, idleDraftDelaySec: 10, now: 16200 });
      const idleFire = AC.resolveQueuedDraftAction(dInfo80, { autoSendIdleDraft: true, composerFocused: true, idleDraftSince: 10000, idleDraftDelaySec: 10, now: 20100 });
      const idlePaused = AC.resolveQueuedDraftAction(dInfo80, { autoSendIdleDraft: true, composerFocused: false, idleDraftSince: 10000, idleDraftDelaySec: 10, idleDraftPausedSig: 'txt:deadbeef', now: 25000 });

      const pillLiveQ = AC.formatPillSummary({ enabled: true, status: 'generating', queuedDraftSig: 'txt:deadbeef', consecutiveCount: 5, maxConsecutive: 8 });
      const pillQueued = AC.formatPillSummary({ enabled: true, status: 'composer_queued', consecutiveCount: 5, maxConsecutive: 8 });
      const pillIdleCd = AC.formatPillSummary({ enabled: true, status: 'composer_draft', idleDraftRemainingSec: 7, consecutiveCount: 5, maxConsecutive: 8 });
      const pillPlainDraft = AC.formatPillSummary({ enabled: true, status: 'composer_draft', idleDraftRemainingSec: 0, consecutiveCount: 5, maxConsecutive: 8 });

        const test80Ok = Boolean(
        AC.DEFAULT_CONFIG.autoSendIdleDraft === true &&
        qWaitGen.action === 'wait_queued' &&
        qWaitTyping.action === 'wait_queued' &&
        qSend.action === 'send_queued' &&
        qEdited.action === 'cancel_queue' && qEdited.clearQueue === true &&
        qCleared.action === 'none' && qCleared.clearQueue === true &&
        qAttach.action === 'cancel_queue' && qAttach.clearQueue === true &&
        idleOff.action === 'wait_draft' &&
        idleTyping.action === 'wait_draft' && idleTyping.resetIdleClock === true &&
        idleStart.action === 'countdown_idle' && idleStart.startIdleClock === true && idleStart.remainingSec === 10 &&
        idleMid.action === 'countdown_idle' && idleMid.remainingSec === 4 &&
        idleFire.action === 'send_idle' &&
        idlePaused.action === 'wait_draft' &&
        pillLiveQ.shortState === 'Live · Queued' &&
        pillQueued.shortState === 'Queued' &&
        pillIdleCd.shortState === 'Draft 7s' &&
        pillPlainDraft.shortState === 'Draft' &&
        acSrc80.includes("sendPillBtn.className = 'send-mini'") &&
        acSrc80.includes("cancelCdBtn.textContent = 'Cancel'") &&
        acSrc80.includes("unqBtn.className = 'queue-mini'") &&
        acSrc80.includes('async function sendExistingUserDraft(') &&
        acSrc80.includes('rebound_ac_autosend_draft_v1') &&
        acSrc80.includes('Keep draft') &&
        acSrc80.includes('Cancel queue')
      );
      ok(
        'Idle Draft Auto-Send & Queue (v3.46.5): ON-by-default 10s pause countdown (works even with background composer focus), pill Send/Cancel, and Enter-while-streaming queue',
        test80Ok,
        JSON.stringify({ qWaitGen, qSend, qEdited, qAttach, idleTyping, idleStart, idleMid, idleFire, idlePaused, pillLiveQ, pillQueued, pillIdleCd })
      );
    }

    // 81. Unified Draft Engine (v3.47.0): mixed attachment+text, attachment-only, upload gate, send-disabled gate, pill/drawer Send+Cancel parity & paste/drop clock reset
    {
      const acSrc81 = fs.readFileSync(path.join(EXT_DIR, 'autocontinue.js'), 'utf8');
      const gem81 = AC.getAdapterForHost('gemini.google.com');
      const claude81 = AC.getAdapterForHost('claude.ai');
      const mkEl81 = (tag, opts = {}) => {
        const attrs = Object.assign({}, opts.attrs || {});
        const node = {
          tagName: String(tag || 'DIV').toUpperCase(),
          isConnected: true,
          isContentEditable: Boolean(opts.isContentEditable),
          disabled: Boolean(opts.disabled),
          className: String(opts.className || ''),
          classList: { contains: c => String(opts.className || '').split(/\s+/).includes(c) },
          parentElement: opts.parent || null,
          children: opts.children || [],
          get textContent() { return typeof opts.getText === 'function' ? opts.getText() : String(opts.text || ''); },
          get innerText() { return typeof opts.getText === 'function' ? opts.getText() : String(opts.text || ''); },
          getAttribute: k => (Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null),
          hasAttribute: k => Object.prototype.hasOwnProperty.call(attrs, k),
          getBoundingClientRect: () => opts.rect || { left: 100, top: 600, width: 420, height: 120, right: 520, bottom: 720 },
          closest: sel => {
            let cur = node;
            while (cur) {
              if (cur._matchSel && cur._matchSel(sel)) return cur;
              cur = cur.parentElement;
            }
            return null;
          },
          contains: other => {
            let cur = other;
            while (cur) {
              if (cur === node) return true;
              cur = cur.parentElement;
            }
            return false;
          },
          querySelector: sel => (opts.qsa ? (opts.qsa(sel)[0] || null) : null),
          querySelectorAll: sel => (opts.qsa ? opts.qsa(sel) : []),
          cloneNode: () => ({
            textContent: typeof opts.getText === 'function' ? opts.getText() : String(opts.text || ''),
            querySelectorAll: () => [],
          }),
          _matchSel: opts.matchSel || null,
        };
        return node;
      };

      // Reproduce exact Zebi Wouldik bug: 2 staged images (Remove attachment x2) + typed text + active blue Send button
      const remBtn1 = mkEl81('button', { attrs: { 'aria-label': 'Remove attachment' }, rect: { left: 526, top: 563, width: 20, height: 20, right: 546, bottom: 583 } });
      const remBtn2 = mkEl81('button', { attrs: { 'aria-label': 'Remove attachment' }, rect: { left: 646, top: 563, width: 20, height: 20, right: 666, bottom: 583 } });
      const sendBtn81 = mkEl81('button', { attrs: { 'aria-label': 'Send message' }, rect: { left: 1042, top: 773, width: 32, height: 32, right: 1074, bottom: 805 } });
      let mixedText81 = 'Par contre, il va falloir m expliquer pourquoi il y a des recherches sur le profil 3.';
      let uploading81 = false;
      let sendEnabled81 = true;
      const prog81 = mkEl81('div', { attrs: { role: 'progressbar' }, rect: { left: 500, top: 560, width: 40, height: 8, right: 540, bottom: 568 } });
      const attWrap81 = mkEl81('div', {
        className: 'attachment-preview',
        rect: { left: 480, top: 550, width: 220, height: 80, right: 700, bottom: 630 },
        qsa: sel => (uploading81 && sel.includes('progressbar') ? [prog81] : []),
      });
      const zone81 = mkEl81('div', {
        className: 'input-area-container',
        matchSel: sel => sel.includes('input-area-container'),
        qsa: sel => {
          if (uploading81 && sel.includes('attachment-preview')) return [attWrap81];
          if (!uploading81 && sel.includes('Remove attachment')) return [remBtn1, remBtn2];
          if (sendEnabled81 && sel.includes('Send message') && sel.includes(':not([disabled])')) return [sendBtn81];
          if (!sendEnabled81 && sel.includes('Send message') && sel.includes('][disabled]')) return [Object.assign({}, sendBtn81, { disabled: true })];
          return [];
        },
      });
      const comp81 = mkEl81('div', {
        isContentEditable: true,
        attrs: { contenteditable: 'true', role: 'textbox', 'aria-label': 'Ask Gemini' },
        parent: zone81,
        getText: () => mixedText81,
      });
      const fakeDoc81 = {
        querySelectorAll: sel => {
          if (sel.includes('Ask') || sel.includes('contenteditable')) return [comp81];
          if (sendEnabled81 && sel.includes('Send message') && sel.includes(':not([disabled])')) return [sendBtn81];
          return [];
        },
      };

      const mixedInfo = AC.inspectComposerDraft(fakeDoc81, gem81, { now: 20000, lastComposerInputAt: 10000 });
      const mixedTypingInfo = AC.inspectComposerDraft(fakeDoc81, gem81, { now: 20000, lastComposerInputAt: 19000 });
      const mixedCdStart = AC.resolveQueuedDraftAction(mixedInfo, { autoSendIdleDraft: true, idleDraftSince: 0, idleDraftDelaySec: 10, now: 20000 });
      const mixedCdFire = AC.resolveQueuedDraftAction(mixedInfo, { autoSendIdleDraft: true, idleDraftSince: 20000, idleDraftDelaySec: 10, now: 30500 });
      const mixedQueued = AC.resolveQueuedDraftAction(mixedInfo, { queuedDraftSig: mixedInfo.signature, isGenerating: false, pendingUserTurn: false });

      // Attachment-only draft (empty text, Send enabled) must also support countdown & Send
      mixedText81 = '';
      const attOnlyInfo = AC.inspectComposerDraft(fakeDoc81, gem81, { now: 20000 });
      const attOnlyCdStart = AC.resolveQueuedDraftAction(attOnlyInfo, { autoSendIdleDraft: true, idleDraftSince: 0, idleDraftDelaySec: 10, now: 20000 });

      // Uploading attachment must hold countdown & queue until upload completes
      uploading81 = true;
      mixedText81 = 'Voici mes captures';
      const uploadingInfo = AC.inspectComposerDraft(fakeDoc81, gem81, { now: 20000 });
      const uploadingHold = AC.resolveQueuedDraftAction(uploadingInfo, { autoSendIdleDraft: true, idleDraftSince: 0, idleDraftDelaySec: 10, now: 20000 });
      const uploadingQHold = AC.resolveQueuedDraftAction(uploadingInfo, { queuedDraftSig: uploadingInfo.signature, isGenerating: false, pendingUserTurn: false });

      // Send button disabled while attachment staged must NOT trigger premature auto-send
      uploading81 = false;
      sendEnabled81 = false;
      const sendDisInfo = AC.inspectComposerDraft(fakeDoc81, gem81, { now: 20000 });
      const sendDisHold = AC.resolveQueuedDraftAction(sendDisInfo, { autoSendIdleDraft: true, idleDraftSince: 10000, idleDraftDelaySec: 10, now: 30000 });

      // Pill summary must show Draft Ns for composer_attachment as well as composer_draft
      const pillAttCd = AC.formatPillSummary({ enabled: true, status: 'composer_attachment', idleDraftRemainingSec: 6, consecutiveCount: 3, maxConsecutive: 8 });
      const claudeHasAttInspect = typeof claude81.inspectComposerAttachment === 'function';

      const test81Ok = Boolean(
        mixedInfo.hasDraft === true &&
        mixedInfo.kind === 'mixed' &&
        mixedInfo.hasAttachment === true &&
        mixedInfo.hasText === true &&
        mixedInfo.isTyping === false &&
        mixedInfo.text.includes('profil 3') &&
        mixedTypingInfo.isTyping === true &&
        mixedCdStart.action === 'countdown_idle' && mixedCdStart.remainingSec === 10 &&
        mixedCdFire.action === 'send_idle' &&
        mixedQueued.action === 'send_queued' &&
        attOnlyInfo.hasDraft === true && attOnlyInfo.kind === 'attachment' && attOnlyInfo.hasAttachment === true &&
        attOnlyCdStart.action === 'countdown_idle' && attOnlyCdStart.remainingSec === 10 &&
        uploadingInfo.uploading === true &&
        uploadingHold.action === 'wait_draft' && uploadingHold.resetIdleClock === true &&
        uploadingQHold.action === 'wait_queued' &&
        sendDisHold.action === 'wait_draft' && sendDisHold.resetIdleClock === true &&
        pillAttCd.shortState === 'Draft 6s' &&
        claudeHasAttInspect &&
        acSrc81.includes("state.status === 'composer_draft' || state.status === 'composer_attachment'")
      );
      ok(
        'Unified Draft Engine (v3.47.0): mixed attachment+text & attachment-only support countdown/Send/Cancel/Queue, upload & Send-disabled gates, and Claude attachment parity',
        test81Ok,
        JSON.stringify({ mixedInfo, mixedTypingInfo, mixedCdStart, mixedCdFire, mixedQueued, attOnlyInfo, attOnlyCdStart, uploadingInfo, uploadingHold, uploadingQHold, sendDisInfo, sendDisHold, pillAttCd, claudeHasAttInspect })
      );
    }

    // 82. Per-session groundTruth isolation & stale/foreign incomplete plan guard (v3.47.2)
    {
      const now82 = 1_766_050_000_000;
      const sharedServerGt = {
        connectedServers: 1,
        runningJobs: 2,
        activeCalls: 1,
        pendingAccessCount: 1,
        pendingAccessSummary: 'task: adb-push',
        hasPlan: true,
        totalSteps: 5,
        doneSteps: 2,
        remainingSteps: 3,
        blockedSteps: 0,
        nextStepTitle: 'Lancer manche A1 (Compact v3)',
        planUpdatedAtMs: now82 - 3 * 3600 * 1000,
        planSessionId: 's-strata',
        planSessionTitle: 'Duel Compact v3',
        planGoal: 'Executer duel Compact v3 Strata',
        servers: [
          {
            port: 9510,
            name: 'projets',
            folder: 'D:/dev/projets',
            runningJobs: 2,
            activeCalls: 1,
            pendingAccessCount: 1,
            pendingAccessSummary: 'task: adb-push',
            hasPlan: true,
            totalSteps: 5,
            doneSteps: 2,
            remainingSteps: 3,
            blockedSteps: 0,
            nextStepTitle: 'Lancer manche A1 (Compact v3)',
            planUpdatedAtMs: now82 - 3 * 3600 * 1000,
            planSessionId: 's-strata',
            planSessionTitle: 'Duel Compact v3',
            planGoal: 'Executer duel Compact v3 Strata',
            planScopes: [
              {
                scope: 'default',
                goal: 'Executer duel Compact v3 Strata',
                sessionId: 's-strata',
                sessionTitle: 'Duel Compact v3',
                totalSteps: 5,
                doneSteps: 2,
                remainingSteps: 3,
                blockedSteps: 0,
                nextStepTitle: 'Lancer manche A1 (Compact v3)',
                updatedAtMs: now82 - 3 * 3600 * 1000,
              },
            ],
            sessions: [
              {
                id: 's-secrets',
                title: 'Am\u00e9lioration gestionnaire de secrets',
                autoFocus: '',
                runningJobs: 0,
                activeCalls: 0,
                pendingAccessCount: 0,
                pendingAccessSummary: '',
              },
              {
                id: 's-tv',
                title: 'CleanYourTV sur minibox',
                autoFocus: '',
                runningJobs: 2,
                activeCalls: 1,
                pendingAccessCount: 1,
                pendingAccessSummary: 'task: adb-push',
              },
            ],
            sessionTitles: ['Am\u00e9lioration gestionnaire de secrets', 'CleanYourTV sur minibox'],
          },
        ],
      };

      // (a) Chat A ("Amelioration du gestionnaire de secrets" - slight article drift "du") matches s-secrets
      //     and MUST NOT inherit s-tv's runningJobs/activeCalls/pendingAccess OR s-strata's stale/foreign plan!
      const scopedSec = AC.resolveScopedGroundTruth(sharedServerGt, {
        projectScope: 'auto',
        chatTitle: 'Am\u00e9lioration du gestionnaire de secrets',
        connectorHints: '@Rebound Mcp/projets',
        lastTurnText: 'Actions ex\u00e9cut\u00e9es et v\u00e9rifi\u00e9es.',
      });
      const planRelevantSec = AC.isPlanRelevantToSession(scopedSec, {
        sessionActivitySinceMs: now82 - 120000,
        chatTitle: 'Am\u00e9lioration du gestionnaire de secrets',
        nowMs: now82,
      });
      const decSec = AC.classifyTurnState(
        {
          isGenerating: false,
          chatTitle: 'Am\u00e9lioration du gestionnaire de secrets',
          lastTurnText: 'Synchronisation effectu\u00e9e.',
          groundTruth: scopedSec,
        },
        {
          continueMode: 'cues_only',
          sessionActivitySinceMs: now82 - 120000,
          nowMs: now82,
        }
      );
      const promptSec = AC.buildContinuationPrompt(
        {
          chatTitle: 'Am\u00e9lioration du gestionnaire de secrets',
          lastTurnText: 'Synchronisation effectu\u00e9e.',
          groundTruth: scopedSec,
        },
        {
          promptPreset: 'dev',
          sessionActivitySinceMs: now82 - 120000,
          nowMs: now82,
        },
        3
      );

      // (b) Chat B ("CleanYourTV sur minibox") sees its own runningJobs=2 and waits in mcp_busy
      const scopedTv = AC.resolveScopedGroundTruth(sharedServerGt, {
        projectScope: 'auto',
        chatTitle: 'CleanYourTV sur minibox',
        connectorHints: '@Rebound Mcp/projets',
        lastTurnText: 'Scan r\u00e9seau en cours.',
      });
      const decTv = AC.classifyTurnState(
        {
          isGenerating: false,
          chatTitle: 'CleanYourTV sur minibox',
          lastTurnText: 'Scan r\u00e9seau en cours.',
          groundTruth: scopedTv,
        },
        {
          continueMode: 'until_done',
          sessionActivitySinceMs: now82 - 120000,
          nowMs: now82,
        }
      );

      // (c) Unowned legacy incomplete plan persisted 2h before session start MUST be ignored
      const legacyStaleGt = {
        connectedServers: 1,
        scopeMatched: true,
        matchedProject: 'projets',
        hasPlan: true,
        totalSteps: 5,
        doneSteps: 2,
        remainingSteps: 3,
        blockedSteps: 0,
        nextStepTitle: 'Lancer manche A1 (Compact v3)',
        planUpdatedAtMs: now82 - 2 * 3600 * 1000,
        planSessionId: '',
        planSessionTitle: '',
        planGoal: 'Duel Compact v3 Strata',
      };
      const legacyRelevant = AC.isPlanRelevantToSession(legacyStaleGt, {
        sessionActivitySinceMs: now82 - 60000,
        chatTitle: 'Am\u00e9lioration gestionnaire de secrets',
        nowMs: now82,
      });
      const promptLegacy = AC.buildContinuationPrompt(
        {
          chatTitle: 'Am\u00e9lioration gestionnaire de secrets',
          lastTurnText: 'Termin\u00e9.',
          groundTruth: legacyStaleGt,
        },
        {
          promptPreset: 'dev',
          sessionActivitySinceMs: now82 - 60000,
          nowMs: now82,
        },
        1
      );

      // (d) Reloaded tab with matching plan updated 5 min ago stays relevant
      const reloadGt = Object.assign({}, legacyStaleGt, {
        planUpdatedAtMs: now82 - 5 * 60 * 1000,
        planSessionTitle: 'Am\u00e9lioration gestionnaire de secrets',
      });
      const reloadRelevant = AC.isPlanRelevantToSession(reloadGt, {
        sessionActivitySinceMs: now82,
        chatTitle: 'Am\u00e9lioration du gestionnaire de secrets',
        nowMs: now82,
      });

      const test82Ok = Boolean(
        scopedSec.scopeMatched === true &&
        scopedSec.matchedSessionId === 's-secrets' &&
        scopedSec.runningJobs === 0 &&
        scopedSec.activeCalls === 0 &&
        scopedSec.pendingAccessCount === 0 &&
        planRelevantSec === false &&
        decSec.state === 'done' && decSec.reason === 'completed_turn' &&
        !promptSec.includes('Compact v3') &&
        scopedTv.matchedSessionId === 's-tv' &&
        scopedTv.runningJobs === 2 &&
        decTv.state === 'mcp_busy' && decTv.action === 'wait' &&
        legacyRelevant === false &&
        !promptLegacy.includes('Compact v3') &&
        reloadRelevant === true
      );
      ok(
        'Per-session groundTruth isolation & stale/foreign incomplete plan guard (v3.47.2): isolates parallel session jobs/access and never leaks stale or other-session plans into Auto-Continue',
        test82Ok,
        JSON.stringify({ scopedSec: { sid: scopedSec.matchedSessionId, jobs: scopedSec.runningJobs, calls: scopedSec.activeCalls, acc: scopedSec.pendingAccessCount }, planRelevantSec, decSec, promptSec, scopedTv: { sid: scopedTv.matchedSessionId, jobs: scopedTv.runningJobs }, decTv, legacyRelevant, reloadRelevant })
      );
    }

    // 83. Gemini React/Base UI Dictate exclusion, reuse-exact-prompt without Lexical re-insert, CDP_CLICK_POINT send fallback & empty-composer guard (v3.47.3)
    {
      const gem83 = AC.getAdapterForHost('gemini.google.com');
      let test83Ok = false;
      let test83Info = {};
      const prevDoc83 = global.document;
      const prevWin83 = global.window;
      const prevInputEv83 = global.InputEvent;
      try {
        if (typeof global.InputEvent === 'undefined') {
          global.InputEvent = class InputEvent { constructor(t, o) { this.type = t; Object.assign(this, o || {}); } };
        }
        const svgStub83 = { tagName: 'SVG' };
        const mkNode83 = (tag, opts = {}) => {
          const attrs = Object.assign({}, opts.attrs || {});
          const n = {
            tagName: String(tag || 'DIV').toUpperCase(),
            isConnected: true,
            disabled: Boolean(opts.disabled),
            isContentEditable: Boolean(opts.isContentEditable),
            get textContent() { return opts.getText ? opts.getText() : (opts.text || ''); },
            get innerText() { return opts.getText ? opts.getText() : (opts.text || ''); },
            className: opts.className || '',
            classList: { contains: c => (opts.classes || []).includes(c) },
            parentElement: opts.parent || null,
            nextElementSibling: null,
            previousElementSibling: null,
            getAttribute: k => (Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null),
            hasAttribute: k => Object.prototype.hasOwnProperty.call(attrs, k),
            getBoundingClientRect: () => ({
              left: opts.left || 0,
              top: opts.top || 0,
              right: (opts.left || 0) + (opts.w || 36),
              bottom: (opts.top || 0) + (opts.h || 36),
              width: opts.w || 36,
              height: opts.h || 36,
            }),
            getClientRects: () => [{}],
            closest: sel => {
              let cur = n;
              while (cur) {
                if (cur._matches && cur._matches(sel)) return cur;
                cur = cur.parentElement;
              }
              return null;
            },
            contains: child => {
              let cur = child;
              while (cur) {
                if (cur === n) return true;
                cur = cur.parentElement;
              }
              return false;
            },
            focus: () => { global.document.activeElement = n; },
            click: () => { if (opts.onClick) opts.onClick(); },
            replaceChildren: () => {},
            appendChild: () => {},
            dispatchEvent: () => true,
            cloneNode: () => ({ textContent: n.textContent, querySelectorAll: () => [] }),
            querySelector: sel => (opts.qs ? opts.qs(sel) : null),
            querySelectorAll: sel => (opts.qsa ? opts.qsa(sel) : []),
            _matches: opts.matches || (() => false),
          };
          return n;
        };

        // (a) Dictate toggle button at far right must NEVER be chosen as Send, and sendState must report 'mic_only'
        const prompt83 = 'Continue (relance auto #1) : termine les etapes restantes.';
        let compText83 = prompt83;
        let showRealSend83 = false;
        let cdpEvents83 = [];
        let execDeleteCalls83 = 0;

        const dictateBtn83 = mkNode83('button', {
          left: 1038, top: 950, w: 32, h: 32,
          text: '',
          attrs: { 'aria-label': 'Dictate', 'aria-pressed': 'false' },
          qs: sel => (sel.includes('svg') ? svgStub83 : null),
        });
        const realSendBtn83 = mkNode83('button', {
          left: 1038, top: 950, w: 36, h: 36,
          text: '',
          attrs: {},
          qs: sel => (sel.includes('svg') ? svgStub83 : null),
          // Synthetic .click() ignored by Base UI; only CDP_CLICK_POINT submits!
          onClick: () => {},
        });
        const zone83 = mkNode83('div', {
          h: 90,
          matches: sel => sel.includes('.input-area'),
          qsa: sel => {
            if (sel.includes('Dictat')) return showRealSend83 ? [] : [dictateBtn83];
            if (sel.includes('button:not([disabled])')) return showRealSend83 ? [realSendBtn83] : [dictateBtn83];
            return [];
          },
        });
        const comp83 = mkNode83('div', {
          isContentEditable: true,
          getText: () => compText83,
          attrs: { contenteditable: 'true', role: 'textbox', 'aria-label': 'Ask Gemini', 'data-lexical-editor': 'true' },
          parent: zone83,
        });
        global.document = {
          hidden: false,
          activeElement: null,
          execCommand: cmd => {
            if (cmd === 'delete') execDeleteCalls83 += 1;
            return false;
          },
          createElement: () => ({ appendChild: () => {}, textContent: '' }),
          createRange: () => ({ selectNodeContents: () => {} }),
          querySelectorAll: sel => {
            if (sel.includes('contenteditable') || sel.includes('Ask')) return [comp83];
            return [];
          },
        };
        global.window = {
          innerWidth: 1232,
          innerHeight: 1055,
          getSelection: () => ({ removeAllRanges: () => {}, addRange: () => {} }),
          __reboundCdpSend: async msg => {
            cdpEvents83.push(msg.type);
            if (msg.type === 'CDP_CLICK_POINT' && showRealSend83 && msg.x >= 1038) {
              compText83 = '';
            }
            return { ok: true };
          },
        };

        const dictateNotSend83 = gem83.findSendButton(global.document) === null;
        const dictateSendState83 = gem83.getComposerSendState(global.document);

        // (b) Existing exact prompt in composer: must reuse without re-inserting and submit via CDP_CLICK_POINT
        showRealSend83 = true;
        const reuseRes83 = await gem83.submitPrompt(global.document, prompt83, {
          allowNonEmpty: true,
          allowStaleOnly: true,
        });
        const reusedWithoutReinsert83 = !cdpEvents83.includes('CDP_INSERT_TEXT') && !cdpEvents83.includes('CDP_PRESS_KEY');
        const submittedViaCdpClick83 = Boolean(reuseRes83 && reuseRes83.ok && compText83 === '' && cdpEvents83.includes('CDP_CLICK_POINT'));

        // (c) Stale Lexical text that fails to clear via CDP Ctrl+A+Backspace: must NOT call execCommand('delete') or double-paste
        cdpEvents83 = [];
        execDeleteCalls83 = 0;
        compText83 = 'Continue (relance auto #1) : ancien texte stale.';
        const staleAbortRes83 = await gem83.submitPrompt(global.document, 'Continue (relance auto #2) : nouveau texte.', {
          allowNonEmpty: true,
          allowStaleOnly: true,
        });
        const noExecDeleteOnLexical83 = execDeleteCalls83 === 0 && !cdpEvents83.includes('CDP_INSERT_TEXT') && staleAbortRes83 && staleAbortRes83.ok === false;

        // (d) Empty composer where CDP_INSERT_TEXT + setEditableValue fail to populate DOM: must NOT falsely return ok:true
        cdpEvents83 = [];
        compText83 = '';
        const emptyFailRes83 = await gem83.submitPrompt(global.document, 'Continue (relance auto #3) : vide.', {
          allowNonEmpty: true,
          allowStaleOnly: true,
        });
        const emptyGuardOk83 = Boolean(emptyFailRes83 && emptyFailRes83.ok === false);

        test83Info = {
          dictateNotSend83,
          dictateSendState83,
          reusedWithoutReinsert83,
          submittedViaCdpClick83,
          noExecDeleteOnLexical83,
          emptyGuardOk83,
          reuseRes83,
          staleAbortRes83,
          emptyFailRes83,
        };
        test83Ok = Boolean(
          dictateNotSend83 &&
          dictateSendState83 === 'mic_only' &&
          reusedWithoutReinsert83 &&
          submittedViaCdpClick83 &&
          noExecDeleteOnLexical83 &&
          emptyGuardOk83
        );
      } finally {
        if (prevDoc83 === undefined) delete global.document; else global.document = prevDoc83;
        if (prevWin83 === undefined) delete global.window; else global.window = prevWin83;
        if (prevInputEv83 === undefined) delete global.InputEvent; else global.InputEvent = prevInputEv83;
      }
      ok(
        'Gemini React/Base UI (v3.47.3): ignores Dictate toggle as Send (mic_only), reuses exact composer prompt without Lexical re-insert, submits via CDP_CLICK_POINT fallback, avoids execCommand(delete) on Lexical, and guards empty-composer false-positive submit',
        test83Ok,
        JSON.stringify(test83Info)
      );
    }

    // 84. Cross-tab/multi-browser attachment isolation, explicit connector veto, real React/Base UI Trial DOM & StyleX Send / form.requestSubmit (v3.48.0)
    {
      const gem84 = AC.getAdapterForHost('gemini.google.com');
      // (a) False title match regression: "Strike of Trois V5 Audit" MUST NOT match "Audit & evolution video-of-trois"
      const crossTitleScore84 = AC.titleMatchScore('Strike of Trois V5 Audit', 'Audit & \u00e9volution video-of-trois');

      // (b) Explicit connector veto: chat citing @Rebound Mcp/jeux-mobiles MUST NOT hijack video-of-trois when jeux-mobiles is offline
      const multiSrv84 = {
        connectedServers: 2,
        servers: [
          {
            port: 9519,
            name: 'video-of-trois',
            folder: 'D:/work/video-of-trois',
            sessions: [
              { id: 'sess-refonte', title: 'Refonte V9 \u2014 Audit visuel direct', autoFocus: '', runningJobs: 0, activeCalls: 0, pendingAccessCount: 0 },
              { id: 'sess-audio', title: 'Montage bande sonore S1E02', autoFocus: '', runningJobs: 0, activeCalls: 0, pendingAccessCount: 0 },
            ],
            sessionTitles: ['Refonte V9 \u2014 Audit visuel direct', 'Montage bande sonore S1E02'],
            pendingAttachments: [
              { id: 301, kind: 'project', path: 'previs/v7/s1e02/kf.png', mimeType: 'image/png', sessionId: 'sess-refonte' },
              { id: 302, kind: 'project', path: 'audio/wave.png', mimeType: 'image/png', sessionId: 'sess-audio' },
            ],
          },
          {
            port: 9502,
            name: 'rebound-mcp',
            folder: 'D:/work/rebound-mcp',
            sessions: [
              { id: 'sess-reb', title: 'Debug auto-attach cross-tab', autoFocus: '', runningJobs: 0, activeCalls: 0, pendingAccessCount: 0 },
            ],
            sessionTitles: ['Debug auto-attach cross-tab'],
            pendingAttachments: [
              { id: 401, kind: 'project', path: 'medias/shot.png', mimeType: 'image/png', sessionId: 'sess-reb' },
            ],
          },
        ],
      };
      const vetoScoped84 = AC.resolveScopedGroundTruth(multiSrv84, {
        projectScope: 'auto',
        chatTitle: 'Strike of Trois V5 Audit',
        connectorHints: '@Rebound Mcp/jeux-mobiles',
        lastTurnText: 'Audit video-of-trois reference mention',
      });
      // (c) Per-session pendingAttachments filtering: sess-audio gets ONLY 302; unmatched session on multi-session server gets 0
      const audioScoped84 = AC.resolveScopedGroundTruth(multiSrv84, {
        projectScope: 'auto',
        chatTitle: 'Montage bande sonore S1E02',
        connectorHints: '@Rebound Mcp/video-of-trois',
        lastTurnText: '',
      });
      const ambiguousSess84 = AC.resolveScopedGroundTruth(multiSrv84, {
        projectScope: 'auto',
        chatTitle: 'Autre discussion libre',
        connectorHints: '@Rebound Mcp/video-of-trois',
        lastTurnText: '',
      });
      // (d) Single-session server with conflicting chat title MUST NOT leak its attachment into another tab
      const singleConflict84 = AC.resolveScopedGroundTruth(multiSrv84, {
        projectScope: 'auto',
        chatTitle: 'Recette tarte aux pommes',
        connectorHints: '@Rebound Mcp/easy-mcp',
        lastTurnText: '',
      });

      // (e) Real React/Base UI Trial DOM: section[aria-label="You"] / [data-testid="user-prompt-bubble"],
      //     section[aria-label="Gemini"][data-testid="model-response"], sidebar <nav> ignored, StyleX <span aria-hidden="true">arrow_upward</span> Send, form.requestSubmit()
      let dom84Ok = false;
      let dom84Info = {};
      const prevDoc84 = global.document;
      const prevWin84 = global.window;
      const prevInputEv84 = global.InputEvent;
      try {
        if (typeof global.InputEvent === 'undefined') {
          global.InputEvent = class InputEvent { constructor(t, o) { this.type = t; Object.assign(this, o || {}); } };
        }
        const mk84 = (tag, opts = {}) => {
          const attrs = Object.assign({}, opts.attrs || {});
          const n = {
            tagName: String(tag || 'DIV').toUpperCase(),
            isConnected: true,
            disabled: Boolean(opts.disabled),
            isContentEditable: Boolean(opts.isContentEditable),
            get textContent() { return opts.getText ? opts.getText() : (opts.text || ''); },
            get innerText() { return opts.getText ? opts.getText() : (opts.text || ''); },
            className: opts.className || '',
            classList: { contains: c => (opts.classes || []).includes(c) },
            parentElement: opts.parent || null,
            nextElementSibling: null,
            previousElementSibling: null,
            getAttribute: k => (Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null),
            hasAttribute: k => Object.prototype.hasOwnProperty.call(attrs, k),
            getBoundingClientRect: () => ({
              left: opts.left || 0,
              top: opts.top || 0,
              right: (opts.left || 0) + (opts.w || 36),
              bottom: (opts.top || 0) + (opts.h || 36),
              width: opts.w || 36,
              height: opts.h || 36,
            }),
            getClientRects: () => [{}],
            closest: sel => {
              let cur = n;
              while (cur) {
                if (cur._matches && cur._matches(sel)) return cur;
                cur = cur.parentElement;
              }
              return null;
            },
            contains: child => {
              let cur = child;
              while (cur) {
                if (cur === n) return true;
                cur = cur.parentElement;
              }
              return false;
            },
            focus: () => { global.document.activeElement = n; },
            click: () => { if (opts.onClick) opts.onClick(); },
            requestSubmit: btn => { if (opts.onRequestSubmit) opts.onRequestSubmit(btn); },
            replaceChildren: () => {},
            appendChild: () => {},
            dispatchEvent: () => true,
            cloneNode: () => ({ textContent: n.textContent, querySelectorAll: () => [] }),
            querySelector: sel => (opts.qs ? opts.qs(sel) : null),
            querySelectorAll: sel => (opts.qsa ? opts.qsa(sel) : []),
            _matches: opts.matches || (() => false),
          };
          return n;
        };

        const navEl84 = mk84('nav', { matches: sel => sel.includes('nav'), text: '@Rebound Mcp/jeux-mobiles sidebar item' });
        const sidebarHintNode84 = mk84('div', {
          parent: navEl84,
          text: '@Rebound Mcp/jeux-mobiles sidebar item',
        });
        const userBubble84 = mk84('div', {
          attrs: { 'data-testid': 'user-prompt-bubble' },
          matches: sel => sel.includes('user-prompt-bubble'),
          text: '@Rebound Mcp/easy-mcp regarde rebound-mcp/rebound-mcp.exe',
        });
        const modelTurn84 = mk84('section', {
          attrs: { 'aria-label': 'Gemini', 'data-testid': 'model-response' },
          matches: sel => sel.includes('model-response'),
          text: 'Analyse termin\u00e9e.',
        });

        let compText84 = 'Rebound Auto a joint directement dans cette conversation : shot.png.';
        let requestSubmitCalled84 = false;
        const form84 = mk84('form', {
          h: 109,
          matches: sel => sel.includes('form'),
          onRequestSubmit: () => {
            requestSubmitCalled84 = true;
            compText84 = '';
          },
        });
        const arrowSpan84 = mk84('span', { attrs: { 'aria-hidden': 'true' }, text: 'arrow_upward' });
        const stylexSendBtn84 = mk84('button', {
          left: 1030, top: 829, w: 32, h: 32,
          attrs: { type: 'submit' },
          parent: form84,
          text: 'arrow_upward',
          qs: sel => (sel.includes('span[aria-hidden="true"]') ? arrowSpan84 : null),
          // Synthetic .click() ignored by React/Base UI; form.requestSubmit() handles it!
          onClick: () => {},
        });
        arrowSpan84.parentElement = stylexSendBtn84;
        arrowSpan84.closest = sel => (sel.includes('button') ? stylexSendBtn84 : null);
        const dictateBtn84 = mk84('button', {
          left: 990, top: 829, w: 32, h: 32,
          attrs: { 'aria-label': 'Dictate', 'aria-pressed': 'false' },
          parent: form84,
          text: 'mic',
        });
        const comp84 = mk84('div', {
          isContentEditable: true,
          parent: form84,
          getText: () => compText84,
          attrs: { contenteditable: 'true', role: 'textbox', 'aria-label': 'Ask Gemini', 'data-lexical-editor': 'true' },
        });
        form84.qsa = sel => {
          if (sel.includes('button[type="submit"]')) return [stylexSendBtn84];
          if (sel.includes('button:not([disabled])')) return [dictateBtn84, stylexSendBtn84];
          return [];
        };

        global.document = {
          hidden: false,
          activeElement: null,
          createRange: () => ({ selectNodeContents: () => {}, collapse: () => {} }),
          querySelectorAll: sel => {
            if (sel === 'model-response' || sel === 'user-query') return [];
            if (sel.includes('[data-testid="model-response"]')) return [modelTurn84];
            if (sel.includes('[data-testid="user-prompt-bubble"]')) return [userBubble84];
            if (sel.includes('[class*="tool"]')) return [sidebarHintNode84, userBubble84, modelTurn84];
            if (sel.includes('span[aria-hidden="true"]')) return [arrowSpan84];
            if (sel.includes('contenteditable') || sel.includes('Ask')) return [comp84];
            return [];
          },
        };
        global.window = {
          innerWidth: 1216,
          innerHeight: 926,
          getSelection: () => ({ removeAllRanges: () => {}, addRange: () => {} }),
        };

        const foundUsers84 = gem84.findUserTurns(global.document);
        const foundModels84 = gem84.findModelTurns(global.document);
        const hints84 = gem84.detectConnectorHints(global.document);
        const extractedConn84 = AC.extractExplicitConnectorNames(hints84);
        const foundSend84 = gem84.findSendButton(global.document);
        const submitRes84 = await gem84.submitPrompt(global.document, compText84, {
          allowNonEmpty: true,
          allowStaleOnly: true,
        });

        dom84Info = {
          foundUsersLen: foundUsers84.length,
          foundModelsLen: foundModels84.length,
          hints84,
          extractedConn84,
          foundSendIsStylex: foundSend84 === stylexSendBtn84,
          requestSubmitCalled84,
          submitRes84,
        };
        dom84Ok = Boolean(
          foundUsers84.length === 1 &&
          foundModels84.length === 1 &&
          hints84.includes('@Rebound Mcp/easy-mcp') &&
          !hints84.includes('jeux-mobiles') &&
          !hints84.includes('rebound-mcp.exe') &&
          extractedConn84.length === 1 &&
          extractedConn84[0].toLowerCase() === 'easy-mcp' &&
          foundSend84 === stylexSendBtn84 &&
          requestSubmitCalled84 &&
          submitRes84 && submitRes84.ok
        );
      } finally {
        if (prevDoc84 === undefined) delete global.document; else global.document = prevDoc84;
        if (prevWin84 === undefined) delete global.window; else global.window = prevWin84;
        if (prevInputEv84 === undefined) delete global.InputEvent; else global.InputEvent = prevInputEv84;
      }

      const acSrc84 = fs.readFileSync(path.join(ROOT, 'extensions/aistudio-bridge/autocontinue.js'), 'utf8');
      const aistudioRs84 = fs.readFileSync(path.join(ROOT, 'rust/src/aistudio.rs'), 'utf8');
      const serverRs84 = fs.readFileSync(path.join(ROOT, 'rust/src/server.rs'), 'utf8');
      const wiringOk84 = Boolean(
        acSrc84.includes("type: 'CLAIM_PENDING_ATTACHMENTS'") &&
        acSrc84.includes("type: 'RELEASE_PENDING_ATTACHMENTS'") &&
        acSrc84.includes('[role="progressbar"]') &&
        aistudioRs84.includes('CLAIM_PENDING_ATTACHMENTS') &&
        aistudioRs84.includes('RELEASE_PENDING_ATTACHMENTS') &&
        aistudioRs84.includes('webkitdirectory') &&
        serverRs84.includes('/api/attachments/claim') &&
        serverRs84.includes('/api/attachments/release')
      );

      ok(
        'v3.48.0 cross-tab/multi-browser attachment isolation (sessionId + atomic claim + connector veto) and real React/Base UI Trial turns, StyleX Send & form.requestSubmit work',
        crossTitleScore84 === 0 &&
          vetoScoped84.scopeMatched === false &&
          vetoScoped84.scopeMode === 'connector_unmatched' &&
          vetoScoped84.pendingAttachments.length === 0 &&
          audioScoped84.scopeMatched === true &&
          audioScoped84.pendingAttachments.length === 1 &&
          audioScoped84.pendingAttachments[0].id === 302 &&
          ambiguousSess84.scopeMatched === true &&
          ambiguousSess84.pendingAttachments.length === 0 &&
          singleConflict84.scopeMatched === true &&
          singleConflict84.matchedProject === 'rebound-mcp' &&
          singleConflict84.pendingAttachments.length === 0 &&
          dom84Ok &&
          wiringOk84,
        JSON.stringify({
          crossTitleScore84,
          vetoMode: vetoScoped84.scopeMode,
          audioAtts: audioScoped84.pendingAttachments.map(a => a.id),
          ambiguousAtts: ambiguousSess84.pendingAttachments.map(a => a.id),
          singleConflictAtts: singleConflict84.pendingAttachments.map(a => a.id),
          dom84Info,
          wiringOk84,
        })
      );

      // 85. v3.49.0 Browser-rights multi-agent invocation guidance in protocol.js (gated by readOnly & browser tools)
      const rwPrompt85 = P.buildSystemInstructions({
        projects: [{ id: 'p85', name: 'demo', folder: 'D:/demo', enabled: true }],
        toolsByProject: {
          p85: [
            { name: 'read_file', description: 'Read', inputSchema: { type: 'object', properties: {} } },
            { name: 'web_agent_sessions', description: 'Web agent sessions', inputSchema: { type: 'object', properties: {} } },
          ],
        },
        transport: 'cdp',
      });
      const roPrompt85 = P.buildSystemInstructions({
        projects: [{ id: 'p85', name: 'demo', folder: 'D:/demo', enabled: true }],
        toolsByProject: {
          p85: [{ name: 'read_file', description: 'Read', inputSchema: { type: 'object', properties: {} } }],
        },
        transport: 'cdp',
      });
      const extRwPrompt85 = P.buildSystemInstructions({
        projects: [{ id: 'p85', name: 'demo', folder: 'D:/demo', enabled: true }],
        toolsByProject: {
          p85: [
            { name: 'read_file', description: 'Read', inputSchema: { type: 'object', properties: {} } },
            { name: 'web_agent_sessions', description: 'Web agent sessions', inputSchema: { type: 'object', properties: {} } },
          ],
        },
        transport: 'ext',
      });
      ok(
        'v3.49.0 buildSystemInstructions announces multi-agent invocation only when browser rights are active (omitted in read-only, respects ext transport)',
        P.isWriteTool('web_agent_sessions') === true &&
          P.isWriteTool('browser_upload') === true &&
          rwPrompt85.includes('## Multi-agent delegation (browser rights active)') &&
          rwPrompt85.includes('aistudio_spawn_swarm or web_agent_sessions') &&
          rwPrompt85.includes('recommendedParentTargetId') &&
          rwPrompt85.includes('parent_target_id') &&
          rwPrompt85.includes('manage_worktree') &&
          !roPrompt85.includes('## Multi-agent delegation (browser rights active)') &&
          extRwPrompt85.includes('## Multi-agent delegation (browser rights active)') &&
          extRwPrompt85.includes('web_agent_sessions') &&
          !extRwPrompt85.includes('aistudio_spawn_swarm'),
        JSON.stringify({
          isWriteWebAgent: P.isWriteTool('web_agent_sessions'),
          isWriteUpload: P.isWriteTool('browser_upload'),
          rwHas: rwPrompt85.includes('## Multi-agent delegation (browser rights active)'),
          roHas: roPrompt85.includes('## Multi-agent delegation (browser rights active)'),
          extHas: extRwPrompt85.includes('## Multi-agent delegation (browser rights active)'),
        })
      );

      // 86. v3.49.3 Strict terminal protocol tag parsing (no false Ask/Done/Wait in prose/tables/parens or bare api-key mentions) + continuation merging for queued/idle/manual user messages when Auto is ON
      const proseAskMid = 'J\'ai identifi\u00e9 le bug sur [REBOUND_ASK] dans autocontinue.js et je vais corriger les tests maintenant.';
      const proseAskParen = 'D\u00e8s que tout est termin\u00e9, termine par [REBOUND_DONE] (ou [REBOUND_ASK] si tu attends un choix humain).';
      const proseAskTable = '| Tag | Effet |\n|---|---|\n| [REBOUND_ASK] | Stoppe pour choix humain |\n| [REBOUND_DONE] | Fin de t\u00e2che |';
      const proseAskEndMeta = 'On ne doit pas d\u00e9clencher sur [REBOUND_ASK].';
      const proseWaitMid = 'Le parseur [REBOUND_WAIT:30s] sera durci dans le lot suivant.';
      const proseApiKeyReport = 'Audit s\u00e9curit\u00e9 : la cl\u00e9 API et le mot de passe sont bien masqu\u00e9s dans les journaux. Je passe aux tests unitaires.';
      const realApiKeyAsk = 'Il manque une cl\u00e9 API requise pour poursuivre ce d\u00e9ploiement.';
      const realTerminalAsk = 'Quelle strat\u00e9gie pr\u00e9f\u00e8res-tu ?\n[REBOUND_ASK]';
      const realTerminalDone = 'Tout est v\u00e9rifi\u00e9 et livr\u00e9.\n[REBOUND_DONE]';
      const realTerminalWait = 'Compilation Rust lanc\u00e9e en arri\u00e8re-plan.\n[REBOUND_WAIT:25s]';
      const realCombinedTags = 'Capture enregistr\u00e9e. [REBOUND_EXTRACT: out/img.png] [REBOUND_DONE]';

      const stProseAskMid = AC.classifyTurnState({ isGenerating: false, lastTurnText: proseAskMid }, { consecutiveCount: 1, maxConsecutive: 10 });
      const stProseAskParen = AC.classifyTurnState({ isGenerating: false, lastTurnText: proseAskParen }, { consecutiveCount: 1, maxConsecutive: 10 });
      const stProseAskTable = AC.classifyTurnState({ isGenerating: false, lastTurnText: proseAskTable }, { consecutiveCount: 1, maxConsecutive: 10 });
      const stProseAskEndMeta = AC.classifyTurnState({ isGenerating: false, lastTurnText: proseAskEndMeta }, { consecutiveCount: 1, maxConsecutive: 10 });
      const stProseApiKey = AC.classifyTurnState({ isGenerating: false, lastTurnText: proseApiKeyReport }, { consecutiveCount: 1, maxConsecutive: 10 });
      const stRealApiKeyAsk = AC.classifyTurnState({ isGenerating: false, lastTurnText: realApiKeyAsk }, { consecutiveCount: 1, maxConsecutive: 10 });
      const stRealTerminalAsk = AC.classifyTurnState({ isGenerating: false, lastTurnText: realTerminalAsk }, { consecutiveCount: 1, maxConsecutive: 10 });
      const stRealTerminalDone = AC.classifyTurnState({ isGenerating: false, lastTurnText: realTerminalDone }, { consecutiveCount: 1, maxConsecutive: 10 });
      const wProseMid = AC.parseWaitDirective(proseWaitMid);
      const wRealTerminal = AC.parseWaitDirective(realTerminalWait);

      // Continuation merging for queued/idle/manual user messages when Auto is ON
      const contPrompt86 = AC.buildContinuationPrompt({ lastTurnText: '\u00c9tape 2 termin\u00e9e.' }, { promptPreset: 'dev' }, 2);
      const mergedMid86 = AC.mergeUserMessageWithContinuation('@Rebound Mcp/easy-mcp v\u00e9rifie aussi Brave', contPrompt86, { isTerminalTurn: false });
      const mergedTermFr86 = AC.mergeUserMessageWithContinuation('Corrige le bug sur les onglets', '', { isTerminalTurn: true });
      const mergedTermEn86 = AC.mergeUserMessageWithContinuation('Fix the multi-tab discovery issue', '', { isTerminalTurn: true });
      const skipSlash86 = AC.mergeUserMessageWithContinuation('/rebound-harness', contPrompt86, { isTerminalTurn: false });
      const skipTagged86 = AC.mergeUserMessageWithContinuation('Fais le build et termine par [REBOUND_DONE]', contPrompt86, { isTerminalTurn: false });
      const skipStale86 = AC.mergeUserMessageWithContinuation(contPrompt86, contPrompt86, { isTerminalTurn: false, lastSubmittedPrompt: contPrompt86 });
      const staleFooterCheck86 = AC.isStaleAutoContinueText(
        '[Auto-Continue active: work through to completion without stopping early; end with [REBOUND_DONE] when finished, [REBOUND_WAIT:30s] if a task is still running, or [REBOUND_ASK] if human input is needed.]',
        '',
        ''
      );
      const acSrc86 = fs.readFileSync(path.join(ROOT, 'extensions/aistudio-bridge/autocontinue.js'), 'utf8');

      ok(
        'v3.49.3 strict terminal protocol tag parsing eliminates false Ask/Done/Wait and merges user messages (queued/idle/manual) with Auto continuation',
        AC.hasExplicitAskTag(proseAskMid) === false &&
          AC.hasExplicitAskTag(proseAskParen) === false &&
          AC.hasExplicitAskTag(proseAskTable) === false &&
          AC.hasExplicitAskTag(proseAskEndMeta) === false &&
          AC.hasExplicitDoneTag(proseAskParen) === false &&
          AC.hasExplicitDoneTag(proseAskTable) === false &&
          wProseMid === null &&
          wRealTerminal && wRealTerminal.waitSeconds === 25 &&
          AC.hasExplicitAskTag(realTerminalAsk) === true &&
          AC.hasExplicitDoneTag(realTerminalDone) === true &&
          AC.hasExplicitDoneTag(realCombinedTags) === true &&
          stProseAskMid.action === 'send_prompt' &&
          stProseAskParen.action === 'send_prompt' &&
          stProseAskTable.action === 'send_prompt' &&
          stProseAskEndMeta.action === 'send_prompt' &&
          stProseApiKey.action === 'send_prompt' &&
          stRealApiKeyAsk.action === 'stop' && stRealApiKeyAsk.reason === 'needs_user_input' &&
          stRealTerminalAsk.action === 'stop' && stRealTerminalAsk.reason === 'needs_user_input' &&
          stRealTerminalDone.action === 'stop' && stRealTerminalDone.reason === 'explicit_completion' &&
          mergedMid86.merged === true &&
          mergedMid86.text.startsWith('@Rebound Mcp/easy-mcp v\u00e9rifie aussi Brave\n\n') &&
          mergedMid86.text.includes(contPrompt86) &&
          mergedTermFr86.merged === true && mergedTermFr86.text.includes('[Auto-Continue actif') &&
          mergedTermEn86.merged === true && mergedTermEn86.text.includes('[Auto-Continue active') &&
          skipSlash86.merged === false && skipSlash86.reason === 'slash_command' &&
          skipTagged86.merged === false && skipTagged86.reason === 'already_tagged' &&
          skipStale86.merged === false && skipStale86.reason === 'already_continuation' &&
          staleFooterCheck86 === true &&
          acSrc86.includes("sendExistingUserDraft('manual_merged')") &&
          acSrc86.includes('mergeUserMessageWithContinuation(draftTxt, baseCont'),
        JSON.stringify({
          stProseAskMid: stProseAskMid.action,
          stProseAskParen: stProseAskParen.action,
          stProseAskTable: stProseAskTable.action,
          stProseAskEndMeta: stProseAskEndMeta.action,
          stProseApiKey: stProseApiKey.action,
          stRealApiKeyAsk,
          wProseMid,
          wRealTerminal,
          mergedMid86: { merged: mergedMid86.merged, reason: mergedMid86.reason },
          mergedTermFr86: { merged: mergedTermFr86.merged, reason: mergedTermFr86.reason },
          skipSlash86,
          skipTagged86,
          skipStale86,
          staleFooterCheck86,
        })
      );

      // 87. v3.50.0 Child-session Auto-Continue external config normalization, cross-world control channel, generic-title attachment leak guard, and multi-agent autonomy guidance
      const normCfg87 = AC.normalizeExternalAutoConfig({
        auto_continue: true,
        max_turns: 18,
        auto_allow: true,
        continue_mode: 'until_done',
        prompt_preset: 'dev',
        min_delay_sec: 4,
      });
      const normInf87 = AC.normalizeExternalAutoConfig({ enabled: false, maxTurns: 0, promptPreset: 'general' });
      const acSrc87 = fs.readFileSync(path.join(ROOT, 'extensions/aistudio-bridge/autocontinue.js'), 'utf8');
      const ctSrc87 = fs.readFileSync(path.join(ROOT, 'extensions/aistudio-bridge/content.js'), 'utf8');
      const singleGenericGt87 = {
        connectedServers: 1,
        servers: [
          {
            name: 'rebound-mcp',
            port: 9521,
            sessionTitles: ['Fix browser targeting'],
            sessions: [{ id: 'sess-owner', title: 'Fix browser targeting', runningJobs: 0, activeCalls: 0 }],
            pendingAttachments: [
              { id: 901, kind: 'project', path: 'docs/spec.png', mimeType: 'image/png', sessionId: 'sess-owner' },
            ],
          },
        ],
      };
      const genericTab87 = AC.resolveScopedGroundTruth(singleGenericGt87, {
        projectScope: 'auto',
        chatTitle: 'New Chat',
        connectorHints: '@Rebound Mcp/rebound-mcp',
        lastTurnText: '',
      });
      const matchingTab87 = AC.resolveScopedGroundTruth(singleGenericGt87, {
        projectScope: 'auto',
        chatTitle: 'Fix browser targeting',
        connectorHints: '@Rebound Mcp/rebound-mcp',
        lastTurnText: '',
      });
      const doneAt93Snap = { isGenerating: false, lastTurnText: 'Toutes les \u00e9tapes sont termin\u00e9es. [REBOUND_DONE]', usageQuota: { pct: 93, source: 'gemini_5h', detail: '5h=93%' }, contextPct: 93, connectorHints: '@Rebound Mcp/easy-mcp' };
      const stEnableWrap93 = AC.classifyTurnState(doneAt93Snap, { consecutiveCount: 0, maxConsecutive: 10, continueMode: 'cues_only', autoWrapUpEnabled: true, autoWrapUpPct: 90, sessionWrapUpSent: false, justEnabled: true });
      const stEmptyChatAt93 = AC.classifyTurnState({ isGenerating: false, lastTurnText: '', usageQuota: { pct: 93, source: 'gemini_5h' }, contextPct: 93 }, { consecutiveCount: 0, maxConsecutive: 10, autoWrapUpEnabled: true, autoWrapUpPct: 90, justEnabled: true });
      const wrapPromptFr88 = AC.buildContinuationPrompt(doneAt93Snap, { maxConsecutive: 10, autoWrapUpEnabled: true, autoWrapUpPct: 90 }, 1);
      const wrapPromptEn88 = AC.buildContinuationPrompt({ isGenerating: false, lastTurnText: 'All tasks are complete.', usageQuota: { pct: 91, source: 'claude_banner' }, contextPct: 91, groundTruth: { connectedServers: 1, serverName: 'rebound-mcp' } }, { maxConsecutive: 10, autoWrapUpEnabled: true, autoWrapUpPct: 90 }, 1);
      const protoWrap88 = P.buildSessionQuotaWrapUpNotice(93, 90, 'context_93pct', { mcpName: '@Rebound Mcp/easy-mcp' });
      ok(
        'v3.50.0 enabling Auto at >=90% immediately sends wrap-up asking for a short, simple next-session prompt mentioning the MCP',
        stEnableWrap93.state === 'needs_wrap_up' && stEnableWrap93.action === 'send_prompt' && stEnableWrap93.isWrapUp === true && stEnableWrap93.reason.includes('quota_wrap_up_on_enable') && stEmptyChatAt93.state === 'idle' && /prompt court et simple/i.test(wrapPromptFr88) && wrapPromptFr88.includes('@Rebound Mcp/easy-mcp') && wrapPromptFr88.includes('[REBOUND_DONE]') && /short, simple copy-paste prompt/i.test(wrapPromptEn88) && wrapPromptEn88.includes('@Rebound Mcp/rebound-mcp') && /short, simple copy-paste prompt/i.test(protoWrap88) && protoWrap88.includes('@Rebound Mcp/easy-mcp') && acSrc87.includes('state.justEnabled = true') && ctSrc87.includes('maybeSendImmediateQuotaWrapUpOnAutoEnable'),
        JSON.stringify({ stEnableWrap93, stEmptyChatAt93, wrapPromptFr88, wrapPromptEn88, protoWrap88 })
      );

      ok(
        'v3.50.0 cross-world Auto-Continue control (auto_continue/max_turns/preset), AI Studio per-tab overrides, generic-title attachment guard, and autonomy guidance',
        normCfg87.enabled === true &&
          normCfg87.maxConsecutive === 18 &&
          normCfg87.autoAllow === true &&
          normCfg87.continueMode === 'until_done' &&
          normCfg87.promptPreset === 'dev' &&
          normCfg87.minDelaySec === 4 &&
          normInf87.enabled === false &&
          normInf87.maxConsecutive === 0 &&
          normInf87.promptPreset === 'general' &&
          acSrc87.includes('rebound-autocontinue-configure') &&
          acSrc87.includes('reboundAcPendingConfig') &&
          acSrc87.includes('reboundAcState') &&
          acSrc87.includes('__reboundAutoContinueControl') &&
          ctSrc87.includes('rebound-autocontinue-configure') &&
          ctSrc87.includes('tabMaxTurnsOverride') &&
          ctSrc87.includes('tabAutoModeOverride') &&
          genericTab87 && genericTab87.pendingAttachments.length === 0 &&
          matchingTab87 && matchingTab87.pendingAttachments.length === 1 &&
          rwPrompt85.includes('auto_continue') &&
          rwPrompt85.includes('max_turns') &&
          rwPrompt85.includes('list_tabs'),
        JSON.stringify({
          normCfg87,
          normInf87,
          genericAtts: genericTab87 && genericTab87.pendingAttachments.length,
          matchingAtts: matchingTab87 && matchingTab87.pendingAttachments.length,
          hasGuidance: rwPrompt85.includes('auto_continue') && rwPrompt85.includes('max_turns') && rwPrompt85.includes('list_tabs'),
        })
      );

      // #89: v3.50.1 prevent Auto-Continue from unexpectedly turning OFF
      const semverOk89 = AC.compareSemver('3.50.1', '3.50.0') > 0 &&
        AC.compareSemver('3.50.1', '3.50.1') === 0 &&
        AC.compareSemver('3.49.5', '3.50.1') < 0;
      const yieldNonCdpOverCdp89 = AC.shouldYieldAutoContinueMount({
        hasCdpBridge: false, existingOwner: 'ac_1', existingVer: '3.50.0', existingHasCdp: true, hostConnected: true, currentVersion: '3.50.1',
      });
      const yieldOlderSameTransport89 = AC.shouldYieldAutoContinueMount({
        hasCdpBridge: true, existingOwner: 'ac_1', existingVer: '3.50.1', existingHasCdp: true, hostConnected: true, currentVersion: '3.50.0',
      });
      const takeOverNewer89 = !AC.shouldYieldAutoContinueMount({
        hasCdpBridge: true, existingOwner: 'ac_1', existingVer: '3.50.0', existingHasCdp: true, hostConnected: true, currentVersion: '3.50.1',
      });
      const upgradeExtToCdp89 = !AC.shouldYieldAutoContinueMount({
        hasCdpBridge: true, existingOwner: 'ac_1', existingVer: '3.50.1', existingHasCdp: false, hostConnected: true, currentVersion: '3.50.1',
      });
      const mkUrl89 = (host, p) => ['https:', '', host, p.replace(/^\//, '')].join('/');
      const carrySameChat89 = AC.extractCarryoverAutoState(
        JSON.stringify({
          enabled: true, maxConsecutive: 25, autoAllow: true, continueMode: 'until_done',
          promptPreset: 'dev', minDelaySec: 5, consecutiveCount: 4, sessionWrapUpSent: false,
          boundConversationUrl: mkUrl89('gemini.google.com', '/u/0/app'),
        }),
        mkUrl89('gemini.google.com', '/u/0/app/abc123def')
      );
      const carryDiffChat89 = AC.extractCarryoverAutoState(
        JSON.stringify({ enabled: true, boundConversationUrl: mkUrl89('gemini.google.com', '/u/0/app/chatA') }),
        mkUrl89('gemini.google.com', '/u/0/app/chatB')
      );
      const claudeNewOk89 = AC.isNewChatUrlTransition(mkUrl89('claude.ai', '/new'), mkUrl89('claude.ai', '/chat/1111-2222')) &&
        AC.isSameConversationUrl(mkUrl89('claude.ai', '/new'), mkUrl89('claude.ai', '/chat/1111-2222'));
      const chatgptNewOk89 = AC.isNewChatUrlTransition(mkUrl89('chatgpt.com', '/'), mkUrl89('chatgpt.com', '/c/9999-8888')) &&
        AC.isSameConversationUrl(mkUrl89('chatgpt.com', '/'), mkUrl89('chatgpt.com', '/c/9999-8888'));
      const waitTurnText89 = 'Build is still running in the background. [REBOUND_WAIT:30s]';
      const stRepeatWait89 = AC.classifyTurnState(
        { isGenerating: false, lastTurnText: waitTurnText89 },
        { consecutiveCount: 2, maxConsecutive: 10, previousTexts: [waitTurnText89] }
      );
      const asyncTurnText89 = 'The build is still running in the background, check back later.';
      const stRepeatAsync89 = AC.classifyTurnState(
        { isGenerating: false, lastTurnText: asyncTurnText89 },
        { consecutiveCount: 2, maxConsecutive: 10, previousTexts: [asyncTurnText89] }
      );
      const realStagText89 = 'Here is the exact same non-waiting paragraph repeated verbatim without any wait cue or progress.';
      const stRealStag89 = AC.classifyTurnState(
        { isGenerating: false, lastTurnText: realStagText89 },
        { consecutiveCount: 2, maxConsecutive: 10, previousTexts: [realStagText89] }
      );
      ok(
        'v3.50.1 prevents Auto-Continue unexpected OFF (semver/CDP mount yield, state carryover, Claude/ChatGPT new-chat URL transition, wait-turn stagnation exemption, transient submit retry)',
        semverOk89 &&
          yieldNonCdpOverCdp89 === true &&
          yieldOlderSameTransport89 === true &&
          takeOverNewer89 === true &&
          upgradeExtToCdp89 === true &&
          carrySameChat89 && carrySameChat89.enabled === true && carrySameChat89.consecutiveCount === 4 && carrySameChat89.maxConsecutive === 25 && carrySameChat89.promptPreset === 'dev' &&
          carryDiffChat89 === null &&
          claudeNewOk89 === true &&
          chatgptNewOk89 === true &&
          stRepeatWait89.action === 'send_prompt' && stRepeatWait89.delaySec === 30 && stRepeatWait89.isAsyncWait === true && stRepeatWait89.state !== 'stagnated' &&
          stRepeatAsync89.action === 'send_prompt' && stRepeatAsync89.delaySec >= 20 && stRepeatAsync89.isAsyncWait === true && stRepeatAsync89.state !== 'stagnated' &&
          stRealStag89.state === 'stagnated' && stRealStag89.action === 'stop' &&
          acSrc87.includes('shouldYieldAutoContinueMount(') &&
          acSrc87.includes('extractCarryoverAutoState(') &&
          acSrc87.includes('consecutiveSubmitFails') &&
          ctSrc87.includes('compareBridgeSemver(') &&
          ctSrc87.includes('carryoverAiStudioState'),
        JSON.stringify({
          semverOk89,
          yieldNonCdpOverCdp89,
          yieldOlderSameTransport89,
          takeOverNewer89,
          upgradeExtToCdp89,
          carrySameChat89,
          carryDiffChat89,
          claudeNewOk89,
          chatgptNewOk89,
          stRepeatWait89,
          stRepeatAsync89,
          stRealStag89,
        })
      );

      // 90. v3.51.0: Agent Ask-mode notification relay + active voice/dictation composer detection (zero false positives)
      const askSnip90 = AC.extractAskSnippet('Option A or Option B?\n[REBOUND_ASK]');
      const mkBtn90 = (attrs, cls = '', textContent = '') => ({
        tagName: 'BUTTON',
        isConnected: true,
        className: cls,
        textContent,
        innerText: textContent,
        disabled: false,
        getAttribute(k) { return attrs[k] !== undefined ? attrs[k] : null; },
        getBoundingClientRect() { return { width: 32, height: 32, top: 10, left: 10, bottom: 42, right: 42 }; },
        closest() { return null; },
        querySelector() { return null; },
      });
      const mkVoiceDoc90 = ({ composerText = '', placeholder = '', btns = [], indicators = [], statuses = [] }) => {
        const comp = {
          tagName: 'DIV',
          textContent: composerText,
          innerText: composerText,
          getAttribute(k) {
            if (k === 'placeholder' || k === 'aria-placeholder') return placeholder || null;
            return null;
          },
          getBoundingClientRect() { return { width: 400, height: 48, top: 10, left: 10, bottom: 58, right: 410 }; },
          closest() { return null; },
          contains() { return false; },
          querySelector() { return null; },
          querySelectorAll() { return []; },
        };
        const zone = {
          querySelectorAll(sel) {
            if (sel === 'button, [role="button"]') return btns;
            if (sel.includes('[role="status"]')) return statuses;
            if (indicators.length && sel.includes('recording')) return indicators;
            return [];
          },
        };
        const adapter = {
          findComposer: () => comp,
          findComposerZone: () => zone,
          getComposerSendState: () => 'mic_only',
          inspectComposerAttachment: () => ({ attached: false, source: 'none', detail: '' }),
        };
        return { doc: {}, adapter };
      };

      const idleMic90 = mkVoiceDoc90({
        btns: [mkBtn90({ 'aria-label': 'Use microphone' }), mkBtn90({ 'aria-label': 'Dictate button' })],
      });
      const idleVoiceRes90 = AC.detectActiveVoiceDictation(idleMic90.doc, idleMic90.adapter);
      const idleDraft90 = AC.inspectComposerDraft(idleMic90.doc, idleMic90.adapter, { now: 10000 });

      const stopListening90 = mkVoiceDoc90({
        btns: [mkBtn90({ 'aria-label': 'Stop listening' })],
      });
      const stopVoiceRes90 = AC.detectActiveVoiceDictation(stopListening90.doc, stopListening90.adapter);
      const stopDraft90 = AC.inspectComposerDraft(stopListening90.doc, stopListening90.adapter, { now: 10000 });

      const frDictation90 = mkVoiceDoc90({
        composerText: 'Ajoute aussi une alerte',
        btns: [mkBtn90({ 'aria-label': 'Arr\u00eater la dict\u00e9e' })],
      });
      const frDraft90 = AC.inspectComposerDraft(frDictation90.doc, frDictation90.adapter, { now: 10000 });

      const pressedMic90 = mkVoiceDoc90({
        btns: [mkBtn90({ 'aria-label': 'Use microphone', 'aria-pressed': 'true' })],
      });
      const pressedDraft90 = AC.inspectComposerDraft(pressedMic90.doc, pressedMic90.adapter, { now: 10000 });

      const listeningPh90 = mkVoiceDoc90({
        placeholder: '\u00c9coute en cours...',
      });
      const phDraft90 = AC.inspectComposerDraft(listeningPh90.doc, listeningPh90.adapter, { now: 10000 });

      const recentClickDraft90 = AC.inspectComposerDraft(idleMic90.doc, idleMic90.adapter, {
        now: 10000,
        lastVoiceBtnClickAt: 9200,
      });

      const qWhileDictating90 = AC.resolveQueuedDraftAction(frDraft90, {
        autoSendIdleDraft: true,
        idleDraftSince: 1000,
        idleDraftDelaySec: 5,
        now: 20000,
      });
      const turnWhileDictating90 = AC.classifyTurnState(
        { isGenerating: false, isDictating: true, hasUserDraft: true, lastTurnText: 'Step 1 done. Continuing.' },
        { consecutiveCount: 0, maxConsecutive: 10 }
      );
      ok(
        'v3.51.0 relays Ask-mode notifications and detects active website audio/dictation modes without false positives on idle mic buttons',
        askSnip90 === 'Option A or Option B?' &&
          acSrc87.includes('NOTIFY_AGENT_ASK') &&
          ctSrc87.includes('NOTIFY_AGENT_ASK') &&
          ctSrc87.includes('isUserDictatingInAiStudio') &&
          idleVoiceRes90.active === false &&
          idleDraft90.hasDraft === false &&
          stopVoiceRes90.active === true &&
          stopDraft90.hasDraft === true && stopDraft90.isDictating === true && stopDraft90.isTyping === true && stopDraft90.kind === 'dictation' &&
          frDraft90.hasDraft === true && frDraft90.isDictating === true && frDraft90.hasText === true && frDraft90.text === 'Ajoute aussi une alerte' &&
          pressedDraft90.hasDraft === true && pressedDraft90.isDictating === true &&
          phDraft90.hasDraft === true && phDraft90.isDictating === true &&
          recentClickDraft90.hasDraft === true && recentClickDraft90.isDictating === true &&
          qWhileDictating90.action === 'wait_draft' && qWhileDictating90.reason === 'user_dictating' &&
          turnWhileDictating90.action === 'wait' && turnWhileDictating90.reason === 'user_dictating',
        JSON.stringify({
          askSnip90,
          idleVoiceRes90,
          idleDraft90,
          stopVoiceRes90,
          stopDraft90,
          frDraft90,
          pressedDraft90,
          phDraft90,
          recentClickDraft90,
          qWhileDictating90,
          turnWhileDictating90,
        })
      );
    }

    // 91. v3.52.0 DeepSeek adapter + <rebound_call> bridge + web-search safety guard
    {
      const dsAdapter = AC.getAdapterForHost('chat.deepseek.com');
      const manifest91 = JSON.parse(fs.readFileSync(path.join(EXT_DIR, 'manifest.json'), 'utf8'));
      const bg91 = fs.readFileSync(path.join(EXT_DIR, 'background.js'), 'utf8');
      const dsCs91 = (manifest91.content_scripts || []).find(cs => Array.isArray(cs.matches) && cs.matches.includes('https://chat.deepseek.com/*'));
      const dsThinkTurn = {
        cloneNode() {
          return {
            querySelectorAll(sel) {
              if (sel.includes('.ds-think-content')) {
                return [{ remove() { this._removed = true; } }];
              }
              return [];
            },
            textContent: 'Final answer without thinking',
          };
        },
        textContent: 'Thinking... Final answer without thinking',
      };
      const mkDsSearchDoc = (pressed) => ({
        querySelectorAll(sel) {
          if (sel.includes('[aria-pressed]')) {
            return [{
              isConnected: true,
              innerText: 'Search',
              textContent: 'Search',
              className: pressed ? 'selected' : '',
              closest: () => null,
              cloneNode: () => ({ textContent: 'Search', querySelectorAll: () => [] }),
              getClientRects: () => [{ width: 80, height: 32 }],
              getBoundingClientRect: () => ({ width: 80, height: 32 }),
              getAttribute: (k) => (k === 'aria-pressed' ? (pressed ? 'true' : 'false') : ''),
            }];
          }
          return [];
        },
      });
      const searchOff91 = AC.detectDeepSeekWebSearchActive(mkDsSearchDoc(false));
      const searchOn91 = AC.detectDeepSeekWebSearchActive(mkDsSearchDoc(true));
      const dsTransition91 = AC.isNewChatUrlTransition('https://chat.deepseek.com/', 'https://chat.deepseek.com/a/chat/s/uuid-1234');
      const dsSame91 = AC.isSameConversationUrl('https://chat.deepseek.com/', 'https://chat.deepseek.com/a/chat/s/uuid-1234');
      const dsNonMatch91 = AC.isSameConversationUrl('https://chat.deepseek.com/a/chat/s/aaa', 'https://chat.deepseek.com/a/chat/s/bbb');
      ok(
        'v3.52.0 adds DeepSeek adapter, <rebound_call> tool bridge wiring, URL transition & web-search safety guard',
        Boolean(dsAdapter) &&
          dsAdapter.id === 'deepseek' &&
          dsAdapter.supportsToolBridge === true &&
          dsAdapter.supportsQuotaMonitor === false &&
          Boolean(manifest91.host_permissions && manifest91.host_permissions.includes('https://chat.deepseek.com/*')) &&
          Boolean(dsCs91 && dsCs91.js.includes('protocol.js') && dsCs91.js.includes('autocontinue.js')) &&
          bg91.includes('https://chat.deepseek.com/*') &&
          dsTransition91 === true &&
          dsSame91 === true &&
          dsNonMatch91 === false &&
          dsAdapter.extractTurnText(dsThinkTurn) === 'Final answer without thinking' &&
          dsAdapter.detectConversationTitle({ title: 'Test chat - DeepSeek' }) === 'Test chat' &&
          searchOff91 === false &&
          searchOn91 === true,
        JSON.stringify({ hasAdapter: Boolean(dsAdapter), dsTransition91, dsSame91, dsNonMatch91, searchOff91, searchOn91, dsCs91 })
      );
    }

    // 92. v3.53.0 Shared Chat-to-Agent engine (DeepSeek + Qwen), 1st-message compact arming, 128k cache/budget, /handoff, @file, Qwen adapter & vignette/updater fixes
    {
      const CA = require(path.join(EXT_DIR, 'chat-agent.js'));
      const manifest92 = JSON.parse(fs.readFileSync(path.join(EXT_DIR, 'manifest.json'), 'utf8'));
      const bg92 = fs.readFileSync(path.join(EXT_DIR, 'background.js'), 'utf8');
      const acSrc92 = fs.readFileSync(path.join(EXT_DIR, 'autocontinue.js'), 'utf8');
      const contentSrc92 = fs.readFileSync(path.join(EXT_DIR, 'content.js'), 'utf8');
      const idxHtml92 = fs.readFileSync(path.join(__dirname, 'interface', 'index.html'), 'utf8');
      const appJs92 = fs.readFileSync(path.join(__dirname, 'interface', 'app.js'), 'utf8');

      const mockProjects92 = [
        { id: 'p1', name: 'rebound-mcp', folder: '/workspace/rebound-mcp', enabled: true, connected: true },
        { id: 'p2', name: 'hidden-proj', folder: '/workspace/hidden', enabled: false, connected: true },
      ];
      const mockTools92 = {
        p1: [
          { name: 'batch_read', description: 'Run read-only calls in parallel', inputSchema: { properties: { calls: { type: 'array' } }, required: ['calls'] } },
          { name: 'read_file', description: 'Read a file', inputSchema: { properties: { path: { type: 'string' }, offset: { type: 'number' }, limit: { type: 'number' } }, required: ['path'] } },
          { name: 'edit_file', description: 'Edit a file', inputSchema: { properties: { path: { type: 'string' }, old_text: { type: 'string' }, new_text: { type: 'string' } }, required: ['path'] } },
          { name: 'virtual_mouse', description: 'Control background virtual mouse cursor', inputSchema: { properties: { action: { type: 'string' } }, required: ['action'] } },
        ],
        p2: [{ name: 'secret_tool', description: 'Should not leak', inputSchema: {} }],
      };
      const pre92 = CA.buildCompactPreamble({ projects: mockProjects92, toolsByProject: mockTools92 });
      const preTokens92 = CA.estimateTokens(pre92);
      const wrapped92 = CA.wrapFirstUserMessage('Fix the bug in app.js', pre92);
      const wrappedSkip92 = CA.wrapFirstUserMessage('/handoff', pre92, { skipSlash: true });
      const helpRes92 = CA.handleReboundHelpCall(
        { project: 'rebound-mcp', tool: 'rebound_help', arguments: { query: 'virtual' } },
        { projects: mockProjects92.filter(p => p.enabled), toolsByProject: mockTools92 }
      );

      const cache92 = CA.createFileReadCache();
      const bigFile92 = '001 | const x = 1;\n'.repeat(80);
      const r1 = cache92.processResult({ tool: 'read_file', project: 'rebound-mcp', arguments: { path: 'src/a.js' } }, { ok: true, tool: 'read_file', project: 'rebound-mcp', text: bigFile92 }, 1);
      const r2 = cache92.processResult({ tool: 'read_file', project: 'rebound-mcp', arguments: { path: 'src/a.js' } }, { ok: true, tool: 'read_file', project: 'rebound-mcp', text: bigFile92 }, 2);
      cache92.invalidateForWrite({ tool: 'edit_file', project: 'rebound-mcp', arguments: { path: 'src/a.js' } });
      const r3 = cache92.processResult({ tool: 'read_file', project: 'rebound-mcp', arguments: { path: 'src/a.js' } }, { ok: true, tool: 'read_file', project: 'rebound-mcp', text: bigFile92 }, 3);

      const fuzzy92 = CA.fuzzyMatchFiles(['rust/src/aistudio.rs', 'interface/app.js', 'extensions/aistudio-bridge/chat-agent.js'], 'chag', 5);
      const atQ92 = CA.extractAtQuery('Please check @app.j', 19);
      const slQ92 = CA.extractSlashQuery('/han', 4);
      const handoff92 = CA.buildHandoffPrompt({
        projects: [mockProjects92[0]],
        snapshot: { plan: '[~] Step 2', gitStatus: ' M app.js', gitDiffStat: 'app.js | 4 ++--' },
        compactPreamble: pre92,
      });
      const compactFmt92 = P.formatToolResults(
        [
          { ok: true, tool: 'read_file', project: 'demo', ms: 5, text: 'a'.repeat(30000) },
          { ok: true, tool: 'read_file', project: 'demo', ms: 5, text: 'b'.repeat(30000) },
        ],
        { maxTotalChars: 28000 }
      );

      const qwHost = 'chat.qwen.ai';
      const qwOrigin = 'https://' + qwHost;
      const qwPattern = qwOrigin + '/*';
      const qwAdapter = AC.getAdapterForHost(qwHost);
      const qwCs92 = (manifest92.content_scripts || []).find(cs => Array.isArray(cs.matches) && cs.matches.includes(qwPattern));
      const qwThinkTurn = {
        cloneNode() {
          return {
            querySelectorAll(sel) {
              if (sel.includes('.qwen-chat-thinking-status-card-title-text')) {
                return [{ remove() { this._removed = true; } }];
              }
              return [];
            },
            textContent: 'Qwen clean answer',
          };
        },
        textContent: 'Thinking... Qwen clean answer',
      };
      const qwTransition92 = AC.isNewChatUrlTransition(qwOrigin + '/', qwOrigin + '/c/qw-999');

      ok(
        'v3.53.0 delivers shared Chat-to-Agent engine (DeepSeek + Qwen), 1st-message arming, 128k cache/budget, /handoff, @file, Qwen adapter, vignette & updater fixes',
        preTokens92 > 80 && preTokens92 < 900 &&
          pre92.includes('rebound-mcp') &&
          !pre92.includes('hidden-proj') &&
          !pre92.includes('AI Studio Markdown') &&
          pre92.includes('rebound_help') &&
          wrapped92.armed === true &&
          wrapped92.text.includes('<!-- REBOUND_CHAT_ARMED:rebound-mcp -->') &&
          wrappedSkip92.armed === false &&
          helpRes92.ok === true && helpRes92.text.includes('virtual_mouse') &&
          !r1.cachedDelta &&
          r2.cachedDelta === true && r2.text.includes('unchanged since turn #1') &&
          !r3.cachedDelta &&
          fuzzy92[0] === 'extensions/aistudio-bridge/chat-agent.js' &&
          atQ92 && atQ92.query === 'app.j' &&
          slQ92 && slQ92.matches.some(m => m.cmd === '/handoff') &&
          handoff92.includes('Session Handoff') && handoff92.includes('[~] Step 2') &&
          compactFmt92.length < 30000 &&
          Boolean(qwAdapter) && qwAdapter.id === 'qwen' && qwAdapter.supportsToolBridge === true &&
          qwAdapter.defaultResultBudgetChars === 28000 &&
          qwAdapter.extractTurnText(qwThinkTurn) === 'Qwen clean answer' &&
          qwAdapter.detectConversationTitle({ title: 'Refactor - Qwen Chat' }) === 'Refactor' &&
          qwTransition92 === true &&
          Boolean(manifest92.host_permissions && manifest92.host_permissions.includes(qwPattern)) &&
          Boolean(qwCs92 && qwCs92.js.includes('protocol.js') && qwCs92.js.includes('chat-agent.js') && qwCs92.js.includes('autocontinue.js')) &&
          bg92.includes(qwPattern) &&
          bg92.includes('LIST_PROJECT_FILES') && bg92.includes('GET_HANDOFF_SNAPSHOT') &&
          acSrc92.includes('pill-collapse-btn') && acSrc92.includes('pill-grip') &&
          contentSrc92.includes('pill-collapse-btn') && contentSrc92.includes('pill-grip') &&
          idxHtml92.includes('class="upd-bar-fill" id="topbar-upd-bar-fill"') &&
          appJs92.includes("updAvail ? `v${appVersion} ↑` : 'v' + appVersion"),
        JSON.stringify({
          preTokens92,
          wrappedArmed: wrapped92.armed,
          helpOk: helpRes92.ok,
          cacheHit: Boolean(r2.cachedDelta),
          cacheInvalidated: !r3.cachedDelta,
          fuzzyTop: fuzzy92[0],
          compactLen: compactFmt92.length,
          hasQw: Boolean(qwAdapter),
          qwTransition92,
        })
      );
    }

    // 93. v3.53.1 Clear 3-part vignette readiness (Bridge / Projects / Thread), ext-reloaded detection, 1st-message race fix, quota 5h wrap-up lock preservation & web_agent_sessions spawn pacing
    {
      const CA93 = require(path.join(EXT_DIR, 'chat-agent.js'));
      const acSrc93 = fs.readFileSync(path.join(EXT_DIR, 'autocontinue.js'), 'utf8');
      const webSessRs93 = fs.readFileSync(path.join(__dirname, 'rust', 'src', 'web_agent_sessions.rs'), 'utf8');

      const rInvalid = CA93.resolveBridgeReadiness({ hasExtension: true, extInvalidated: true, connectedCount: 0, selectedCount: 0, threadArmed: false, autoArm: true, isBlankChat: true });
      const rNoProj = CA93.resolveBridgeReadiness({ hasExtension: true, lastSyncAt: Date.now(), connectedCount: 0, selectedCount: 0, totalConfigured: 0, threadArmed: false, autoArm: true, isBlankChat: true });
      const rSyncErr = CA93.resolveBridgeReadiness({ hasExtension: true, lastSyncAt: Date.now(), lastSyncError: 'Network down', connectedCount: 0, selectedCount: 0, threadArmed: false, autoArm: true, isBlankChat: true });
      const rSyncing = CA93.resolveBridgeReadiness({ hasExtension: true, syncing: true, connectedCount: 1, selectedCount: 1, threadArmed: false, autoArm: true, isBlankChat: true });
      const rAutoArm = CA93.resolveBridgeReadiness({ hasExtension: true, lastSyncAt: Date.now(), connectedCount: 2, selectedCount: 1, threadArmed: false, autoArm: true, isBlankChat: true });
      const rArmed = CA93.resolveBridgeReadiness({ hasExtension: true, lastSyncAt: Date.now(), connectedCount: 2, selectedCount: 1, threadArmed: true, armedProjects: ['rebound-mcp'], autoArm: true, isBlankChat: false });

      const armedDomDoc = {
        querySelectorAll() { return []; },
      };
      const fakeArmedAdapter = {
        findUserTurns() {
          return [{
            dataset: { reboundRawText: '<!-- REBOUND_MCP_START -->\n<!-- REBOUND_CHAT_ARMED:rebound-mcp,easy-mcp -->\nHello' },
            textContent: 'Hello',
            querySelector() { return null; },
          }];
        },
        findModelTurns() { return []; },
        extractTurnText(el) { return el.textContent || ''; },
      };
      const detectedArmed = CA93.detectThreadArmedState(armedDomDoc, fakeArmedAdapter);

      ok(
        'v3.53.1 separates Bridge / Projects / Thread readiness, fixes 1st-message arming race, preserves 90%+ quota wrap-up lock & polishes web_agent_sessions spawn pacing',
        rInvalid.overall === 'err' && rInvalid.pillChip === 'Reload' && rInvalid.extension.label === 'Reload tab' &&
          rNoProj.overall === 'warn' && rNoProj.pillChip === 'No proj' &&
          rSyncErr.overall === 'err' && rSyncErr.pillChip === 'Sync err' &&
          rSyncing.overall === 'syncing' && rSyncing.pillChip === 'Sync' &&
          rAutoArm.overall === 'warn' && rAutoArm.pillChip === 'Auto-arm' && rAutoArm.projects.label === '1/2 sel' &&
          rArmed.overall === 'ok' && rArmed.pillChip === 'Armed' && rArmed.thread.label === 'Armed' &&
          detectedArmed.armed === true && detectedArmed.projects.length === 2 && detectedArmed.projects[0] === 'rebound-mcp' &&
          acSrc93.includes('function shouldInterceptFirstMessageArm(') &&
          acSrc93.includes('data-rebound-readiness-strip') &&
          acSrc93.includes('alreadyHighQuota') &&
          acSrc93.includes('alreadyHighClick') &&
          acSrc93.includes('isExtInvalidatedError') &&
          acSrc93.includes('More settings') &&
          (acSrc93.match(/data-rebound-toolbridge-box/g) || []).length === 1 &&
          webSessRs93.includes('wait_for_tab_ready') &&
          webSessRs93.includes('configure_tab_with_retries') &&
          webSessRs93.includes('modelGuardBlocked'),
        JSON.stringify({ rInvalid, rNoProj, rSyncErr, rSyncing, rAutoArm, rArmed, detectedArmed })
      );
    }
    // 94. v3.54.0 Opt-out anti-misclick confirmations across dashboard UI, Integrate tab, Auto-Continue & Chat-to-Agent DOM cards
    {
      const AC94 = require(path.join(EXT_DIR, 'autocontinue.js'));
      const acSrc94 = fs.readFileSync(path.join(EXT_DIR, 'autocontinue.js'), 'utf8');
      const caSrc94 = fs.readFileSync(path.join(EXT_DIR, 'chat-agent.js'), 'utf8');
      const appSrc94 = fs.readFileSync(path.join(__dirname, 'interface', 'app.js'), 'utf8');
      const intSrc94 = fs.readFileSync(path.join(__dirname, 'interface', 'modules', 'integrate.js'), 'utf8');
      const htmlSrc94 = fs.readFileSync(path.join(__dirname, 'interface', 'index.html'), 'utf8');

      ok(
        'v3.54.2 enforces opt-out anti-misclick confirmations on destructive actions while keeping Auto-Continue STOP and draft-pause brakes instant',
        AC94.DEFAULT_CONFIG.confirmDestructive === true &&
          AC94.compareSemver(AC94.AUTOCONTINUE_VERSION, '3.54.2') >= 0 &&
          acSrc94.includes('function requestUiConfirm(') &&
          acSrc94.includes('data-rebound-ui-confirm') &&
          acSrc94.includes('data-rebound-confirm-toggle') &&
          acSrc94.includes('confirmDestructive: state.confirmDestructive !== false') &&
          !acSrc94.includes("title: 'Stop Auto-Continue?'") &&
          !acSrc94.includes("title: 'Cancel queued draft auto-send?'") &&
          !acSrc94.includes("title: 'Cancel draft auto-send countdown?'") &&
          !acSrc94.includes("title: 'Pause idle auto-send and keep draft?'") &&
          acSrc94.includes("title: 'Reset all counters?'") &&
          acSrc94.includes("title: 'Ignore this draft and continue?'") &&
          caSrc94.includes("bRej.dataset.armed !== '1'") &&
          caSrc94.includes('Confirm Reject?') &&
          htmlSrc94.includes('id="set-confirm-destructive"') &&
          htmlSrc94.includes('id="ed-confirm-destructive"') &&
          appSrc94.includes("let confirmDestructive = localStorage.getItem('confirm_destructive') !== '0';") &&
          appSrc94.includes("t('ui.confirm.undo_file'") &&
          appSrc94.includes("t('ui.confirm.clear_terminal'") &&
          appSrc94.includes("t('ui.confirm.ide_revert'") &&
          appSrc94.includes("t('ui.confirm.ide_overwrite'") &&
          appSrc94.includes("t('ui.confirm.stop_project'") &&
          appSrc94.includes("t('ui.confirm.stop_sandbox'") &&
          appSrc94.includes("t('ui.confirm.rotate_key'") &&
          appSrc94.includes("t('ui.confirm.stop_job'") &&
          appSrc94.includes("t('ui.confirm.clear_debug'") &&
          appSrc94.includes("t('ui.confirm.auto_approve_session'") &&
          intSrc94.includes("t('ui.confirm.ro_revoke'") &&
          intSrc94.includes("t('ui.confirm.ro_rotate'") &&
          intSrc94.includes("t('ui.confirm.aistudio_disconnect'") &&
          intSrc94.includes("t('ui.confirm.aistudio_swarm_stop'"),
        'confirmDestructive audit'
      );

      // DeepSeek / Qwen code-block banner UI chrome ("jsonCopier...", "textCopier...") must never break <rebound_call> JSON parsing
      const P94 = require(path.join(EXT_DIR, 'protocol.js'));
      const dsJsonCall = P94.extractToolCalls(
        '<rebound_call>\njsonCopierT\u00e9l\u00e9charger{"project":"projets","tool":"batch_read","arguments":{"calls":[{"tool":"list_directory","arguments":{}}]}}\n</rebound_call>'
      );
      const dsTextCall = P94.extractToolCalls(
        '<rebound_call>\ntextCopierT\u00e9l\u00e9charger{"project":"projets","tool":"list_directory","arguments":{}}Copier\n</rebound_call>'
      );
      const dsStillBad = P94.extractToolCalls('<rebound_call>\nnot json at all\n</rebound_call>');
      ok(
        'v3.54.2 strips DeepSeek/Qwen code-block UI banners (jsonCopier/textCopier) in extractToolCalls & extractTurnText while keeping real parse errors',
        dsJsonCall.length === 1 &&
          dsJsonCall[0].valid === true &&
          dsJsonCall[0].tool === 'batch_read' &&
          dsJsonCall[0].project === 'projets' &&
          dsTextCall.length === 1 &&
          dsTextCall[0].valid === true &&
          dsTextCall[0].tool === 'list_directory' &&
          dsStillBad.length === 1 &&
          dsStillBad[0].valid === false &&
          acSrc94.includes('.md-code-block-banner') &&
          acSrc94.includes('.qwen-markdown-code-header'),
        JSON.stringify({ dsJsonCall, dsTextCall, dsStillBad })
      );
      // #95: DeepSeek/Qwen anti-confusion preamble, armed auto-continue <rebound_call> reminder & DOM <rebound_call> restoration
      const CA95 = require(path.join(EXT_DIR, 'chat-agent.js'));
      const AC95 = require(path.join(EXT_DIR, 'autocontinue.js'));
      const pre95 = CA95.buildCompactPreamble({
        projects: [{ id: 'p1', name: 'demo-app', folder: '/tmp/demo-app', enabled: true, connected: true }],
        toolsByProject: { p1: [{ name: 'batch_read', inputSchema: { properties: { calls: {} }, required: ['calls'] } }] },
        instructionsByProject: {},
      });
      const armedPromptFr = AC95.buildContinuationPrompt(
        { lastTurnText: 'Je vais inspecter le projet maintenant.' },
        { promptPreset: 'general', toolBridgeArmed: true },
        1
      );
      const unarmedPromptFr = AC95.buildContinuationPrompt(
        { lastTurnText: 'Je vais inspecter le projet maintenant.' },
        { promptPreset: 'general', toolBridgeArmed: false },
        1
      );
      const armedPromptEn = AC95.buildContinuationPrompt(
        { lastTurnText: 'I will inspect the project now.' },
        { promptPreset: 'dev', toolBridgeArmed: true },
        2
      );
      ok(
        'v3.54.3 clarifies literal <rebound_call> text bridge in preamble, reminds armed auto-continue turns, and restores DOM <rebound_call> elements',
        pre95.includes('NOT a native/internal function call') &&
          pre95.includes('never inside thoughts/reasoning') &&
          armedPromptFr.includes('<rebound_call>') &&
          !unarmedPromptFr.includes('<rebound_call>') &&
          armedPromptEn.includes('<rebound_call>') &&
          AC95.isStaleAutoContinueText(armedPromptFr, '', '', []) &&
          acSrc94.includes('function restoreDomReboundCallTags('),
        JSON.stringify({ preHasWarn: pre95.includes('NOT a native/internal function call'), armedPromptFr, unarmedPromptFr })
      );

      // #96: Vignette drawer closes on outside click (composedPath) & Escape + extension-first bridge (no CDP required)
      const bgSrc96 = fs.readFileSync(path.join(EXT_DIR, 'background.js'), 'utf8');
      const ctSrc96 = fs.readFileSync(path.join(EXT_DIR, 'content.js'), 'utf8');
      ok(
        'v3.55.0 closes vignette drawer on outside click/Escape and routes tab/groundTruth/RPC bridge through extension without CDP',
        AC95.compareSemver(AC95.AUTOCONTINUE_VERSION, '3.56.0') >= 0 &&
          /const BRIDGE_VERSION = '3\.\d+\.\d+';/.test(ctSrc96) &&
          acSrc94.includes("document.addEventListener('pointerdown', onDocPointerDown, true)") &&
          acSrc94.includes("document.removeEventListener('pointerdown', onDocPointerDown, true)") &&
          acSrc94.includes('path.includes(host)') &&
          ctSrc96.includes("document.addEventListener('pointerdown', onDocPointerDown, true)") &&
          ctSrc96.includes("document.removeEventListener('pointerdown', onDocPointerDown, true)") &&
          ctSrc96.includes("ev.key === 'Escape' && drawerOpen") &&
          bgSrc96.includes("chrome.runtime.getURL('bridge-local.json')") &&
          bgSrc96.includes("'/api/ext/heartbeat'") &&
          bgSrc96.includes("'/api/ext/rpc'") &&
          bgSrc96.includes('syncAutoProjectsFromHeartbeat') &&
          bgSrc96.includes('executeExtensionCommands') &&
          bgSrc96.includes("case 'GET_AUTOCONTINUE_GROUND_TRUTH':") &&
          bgSrc96.includes("case 'SAVE_GENERATED_MEDIA':") &&
          acSrc94.includes("sendToolBridgeMsg({ type: 'GET_AUTOCONTINUE_GROUND_TRUTH' })") &&
          acSrc94.includes('extension bridge ready (no running MCP server)'),
        'v3.55.0 outside-click & extension-bridge audit'
      );

      // #97: v3.56.0 real-time SSE push stream, background tab tick port, Lexical paste without CDP, and Integrate Extension-first UI
      const intSrc97 = fs.readFileSync(path.join(__dirname, 'interface', 'modules', 'integrate.js'), 'utf8');
      const man97 = JSON.parse(fs.readFileSync(path.join(EXT_DIR, 'manifest.json'), 'utf8'));
      ok(
        'v3.56.0 wires real-time SSE extension push, typed tab/upload commands, background tick port, Lexical paste, and Extension-first Integrate UX',
        AC95.compareSemver(man97.version, '3.56.0') >= 0 &&
          Array.isArray(man97.permissions) && man97.permissions.includes('tabs') &&
          bgSrc96.includes('/api/ext/events?') &&
          bgSrc96.includes("'/api/ext/reply'") &&
          bgSrc96.includes("port.name !== 'rebound-tab-tick'") &&
          bgSrc96.includes("type === 'EXT_LIST_TABS'") &&
          bgSrc96.includes("type === 'EXT_OPEN_TAB'") &&
          bgSrc96.includes("type === 'EXT_PROBE_TAB'") &&
          bgSrc96.includes("type === 'EXT_CONFIGURE_TAB'") &&
          bgSrc96.includes("type === 'EXT_SEND_PROMPT'") &&
          bgSrc96.includes("type === 'EXT_READ_TAB'") &&
          bgSrc96.includes("type === 'EXT_UPLOAD_FILES'") &&
          acSrc94.includes('insertTextLexicalSafe') &&
          acSrc94.includes("name: 'rebound-tab-tick'") &&
          ctSrc96.includes("name: 'rebound-tab-tick'") &&
          intSrc97.includes("'aistudio-open-ext-dir'") &&
          intSrc97.includes('ais_ext_live_badge'),
        'v3.56.0 real-time extension bridge audit'
      );

      // #98: v3.57.0 DeepSeek/Qwen Full Auto accept-all override, standalone Auto-click Continue, clean menu & multi-profile extension sync
      const ds98 = AC95.getAdapterForHost('chat.deepseek.com');
      const qw98 = AC95.getAdapterForHost('chat.qwen.ai');
      const makeBtn98 = (txt, aria) => ({
        tagName: 'BUTTON',
        textContent: txt,
        disabled: false,
        isConnected: true,
        offsetParent: {},
        getBoundingClientRect: () => ({ width: 80, height: 32 }),
        getAttribute: k => (k === 'aria-label' ? (aria || '') : null),
        closest: () => null,
        cloneNode: () => ({ textContent: txt, querySelectorAll: () => [] }),
      });
      const rootOf98 = btn => ({ querySelectorAll: () => [btn] });
      const dsContFr = ds98.findContinueButton(rootOf98(makeBtn98('Continuer la r\u00e9ponse')));
      const dsContAria = ds98.findContinueButton(rootOf98(makeBtn98('', 'Continue generating')));
      const dsContZh = ds98.findContinueButton(rootOf98(makeBtn98('继续')));
      ok(
        'v3.57.0 adds DeepSeek/Qwen Full Auto accept-all override, standalone Auto-click Continue, persisted clean drawer & immediate SSE reconnect',
        AC95.compareSemver(man97.version, '3.57.0') >= 0 &&
          AC95.compareSemver(AC95.AUTOCONTINUE_VERSION, '3.57.0') >= 0 &&
          /const BRIDGE_VERSION = '3\.(?:5[7-9]|[6-9]\d)\.\d+';/.test(ctSrc96) &&
          AC95.DEFAULT_CONFIG.autoClickContinue === false &&
          AC95.DEFAULT_CONFIG.toolBridgeAllowWebWrites === false &&
          ds98 && ds98.supportsAllowPrompts === false &&
          qw98 && qw98.supportsAllowPrompts === false &&
          Boolean(dsContFr && dsContAria && dsContZh) &&
          acSrc94.includes('function tryStandaloneAutoClickContinue()') &&
          acSrc94.includes('data-rebound-autoclick-continue') &&
          acSrc94.includes('data-rebound-allow-web-writes') &&
          acSrc94.includes('data-rebound-accept-all-btn') &&
          acSrc94.includes('data-rebound-max-retries') &&
          acSrc94.includes('rebound_chat_allow_web_writes_v1:') &&
          acSrc94.includes('rebound_ac_autoclick_continue_v1:') &&
          acSrc94.includes('if (adapter.supportsAllowPrompts !== false)') &&
          acSrc94.includes('if (allowProjectSelector && !adapter.supportsToolBridge && activeProjs.length)') &&
          bgSrc96.includes('allowWebWrites: false') &&
          bgSrc96.includes('const allowWebWrites = Boolean(msg.allowWebWrites || settings.allowWebWrites)') &&
          bgSrc96.includes('cachedLocalBridgeAt = 0;'),
        'v3.57.0 DeepSeek/Qwen Full Auto, standalone Auto-click Continue & SSE reconnect audit'
      );

      // #99: v3.57.0 error-scoped findRetryButton prevents clicking message #1 Retry/Regenerate across Claude/Gemini/DeepSeek/Qwen
      const cl99 = AC95.getAdapterForHost('claude.ai');
      const gm99 = AC95.getAdapterForHost('gemini.google.com');
      const mkBtn99 = (lbl, aria, opts) => {
        const o = opts || {};
        const btn = {
          tagName: 'BUTTON',
          textContent: lbl,
          disabled: false,
          isConnected: true,
          getBoundingClientRect: () => ({ width: 24, height: 24 }),
          getAttribute: k => (k === 'aria-label' ? (aria || '') : null),
          closest: sel => (typeof o.closest === 'function' ? o.closest(sel) : null),
          cloneNode: () => ({ textContent: lbl, querySelectorAll: () => [] }),
          contains: n => n === btn,
        };
        return btn;
      };
      const turn1Btn = mkBtn99('Retry', 'Retry');
      const turn1Regen = mkBtn99('Regenerate', 'Regenerate');
      const turn1El = {
        tagName: 'DIV',
        textContent: 'First answer',
        closest: () => null,
        contains: n => n === turn1Btn || n === turn1Regen,
        querySelectorAll: sel => (String(sel).includes('button') ? [turn1Btn, turn1Regen] : []),
      };
      const turn2Btn = mkBtn99('Retry', 'Retry');
      const turn2El = {
        tagName: 'DIV',
        textContent: 'Latest answer',
        closest: () => null,
        contains: n => n === turn2Btn,
        querySelectorAll: sel => (String(sel).includes('button') ? [turn2Btn] : []),
      };
      const errBtn = mkBtn99('Retry', 'Retry');
      const errBox = {
        tagName: 'DIV',
        textContent: 'Something went wrong. Please try again.',
        isConnected: true,
        getBoundingClientRect: () => ({ width: 200, height: 40 }),
        closest: () => null,
        querySelectorAll: sel => (String(sel).includes('button') ? [errBtn] : []),
      };
      const normalMultiTurnDoc = {
        querySelectorAll: sel => {
          const s = String(sel);
          if (s.includes('assistant-message') || s.includes('model-response') || s.includes('ds-markdown') || s.includes('response-message-content')) {
            return [turn1El, turn2El];
          }
          if (s.includes('[role="alert"]')) return [];
          if (s.includes('button')) return [turn1Btn, turn1Regen, turn2Btn];
          return [];
        },
      };
      const errBannerDoc = {
        querySelectorAll: sel => {
          const s = String(sel);
          if (s.includes('assistant-message') || s.includes('model-response') || s.includes('ds-markdown') || s.includes('response-message-content')) {
            return [turn1El, turn2El];
          }
          if (s.includes('[role="alert"]')) return [errBox];
          if (s.includes('button')) return [turn1Btn, turn2Btn, errBtn];
          return [];
        },
      };
      const globalErrNoContainerDoc = {
        querySelectorAll: sel => {
          const s = String(sel);
          if (s.includes('assistant-message')) return [turn1El, turn2El];
          if (s.includes('[role="alert"]') || s.includes('error')) {
            return [{
              tagName: 'DIV',
              textContent: 'Server is busy. Please try again.',
              isConnected: true,
              getBoundingClientRect: () => ({ width: 200, height: 40 }),
              closest: () => null,
              querySelectorAll: () => [],
            }];
          }
          if (s.includes('button')) return [turn1Btn, turn2Btn];
          return [];
        },
      };
      const noErrDecision99 = AC95.classifyTurnState(
        { isGenerating: false, hasRetryButton: true, errorText: '', lastTurnText: 'Here is step 1.' },
        { consecutiveRetries: 0, maxRetries: 2, continueMode: 'cues_only' }
      );
      ok(
        'v3.57.0 scopes findRetryButton to explicit retryable errors/last turn and blocks click_retry without error text across all 4 adapters',
        cl99.findRetryButton(normalMultiTurnDoc) === null &&
          gm99.findRetryButton(normalMultiTurnDoc) === null &&
          ds98.findRetryButton(normalMultiTurnDoc) === null &&
          qw98.findRetryButton(normalMultiTurnDoc) === null &&
          cl99.findRetryButton(errBannerDoc) === errBtn &&
          gm99.findRetryButton(errBannerDoc) === errBtn &&
          ds98.findRetryButton(errBannerDoc) === errBtn &&
          qw98.findRetryButton(errBannerDoc) === errBtn &&
          cl99.findRetryButton(globalErrNoContainerDoc) === turn2Btn &&
          AC95.isRetryableErrorText('Server is busy, please try again later.') === true &&
          AC95.isRetryableErrorText('You stopped this response') === false &&
          noErrDecision99.action !== 'click_retry',
        'v3.57.0 error-scoped findRetryButton audit'
      );

      // #100: Mode Safe semi-automatique (Natif) across Gemini, Claude, DeepSeek & Qwen (prefill without sending, highlight native button, jitter & hourly cap)
      const now100 = 1798000000000;
      const normCfg100 = AC95.normalizeExternalAutoConfig({
        safe_mode: true,
        jitter_max_sec: 99,
        hourly_cap: 750,
      });
      const carry100 = AC95.extractCarryoverAutoState(
        {
          enabled: true,
          safeMode: true,
          jitterMaxSec: 12,
          hourlyCap: 25,
          boundConversationUrl: 'https://gemini.google.com/app/abc123',
        },
        'https://gemini.google.com/app/abc123'
      );
      const pruned100 = AC95.pruneHourlyActionLog([now100 - 3700000, now100 - 10000, now100 - 5000], now100);
      const capOpen100 = AC95.checkHourlyCap(pruned100, 0, now100);
      const capUnder100 = AC95.checkHourlyCap(pruned100, 3, now100);
      const capFull100 = AC95.checkHourlyCap(pruned100, 2, now100);
      const actSend100 = AC95.resolveSafeModeAction({ action: 'send_prompt' });
      const actSendRetry100 = AC95.resolveSafeModeAction({ action: 'send_retry' });
      const actAllow100 = AC95.resolveSafeModeAction({ action: 'click_allow' });
      const actCont100 = AC95.resolveSafeModeAction({ action: 'click_continue' });
      const actConf100 = AC95.resolveSafeModeAction({ action: 'click_confirm' });
      const actRetry100 = AC95.resolveSafeModeAction({ action: 'click_retry' });
      const actAttach100 = AC95.resolveSafeModeAction({ action: 'attach_and_send' });
      const actWait100 = AC95.resolveSafeModeAction({ action: 'wait' });

      // Ensure insertDraftIntoComposer populates textarea & contenteditable WITHOUT triggering Send or Enter
      const taEvents100 = [];
      const taMock100 = {
        tagName: 'TEXTAREA',
        value: '',
        focus() { taEvents100.push('focus'); },
        dispatchEvent(ev) { taEvents100.push(ev && ev.type); },
      };
      const insTa100 = AC95.insertDraftIntoComposer(taMock100, 'Continue please', { doc: null, win: null });
      const ceEvents100 = [];
      const ceMock100 = {
        tagName: 'DIV',
        isContentEditable: true,
        textContent: '',
        classList: { contains: () => false },
        closest: () => null,
        hasAttribute: () => false,
        getAttribute: k => (k === 'contenteditable' ? 'true' : null),
        focus() { ceEvents100.push('focus'); },
        dispatchEvent(ev) { ceEvents100.push(ev && ev.type); },
      };
      const insCe100 = AC95.insertDraftIntoComposer(ceMock100, 'Draft reply', { doc: null, win: null });
      const pillSafeSend100 = AC95.formatPillSummary({
        enabled: true,
        safeMode: true,
        status: 'safe_pending',
        safePending: { buttonKind: 'send' },
        consecutiveCount: 2,
        maxConsecutive: 8,
      });
      const pillSafeAllow100 = AC95.formatPillSummary({
        enabled: true,
        safeMode: true,
        status: 'safe_pending',
        safePending: { buttonKind: 'allow' },
        consecutiveCount: 1,
        maxConsecutive: 8,
      });
      const pillSafeOff100 = AC95.formatPillSummary({
        enabled: false,
        safeMode: true,
        status: 'off',
      });
      const allFourSafeAdapters100 = [gm99, cl99, ds98, qw98].every(
        ad =>
          ad &&
          typeof ad.findComposer === 'function' &&
          typeof ad.findSendButton === 'function' &&
          typeof ad.findContinueButton === 'function' &&
          typeof ad.findRetryButton === 'function'
      );
      ok(
        'Mode Safe semi-automatique (Natif) prefills drafts without sending, highlights native buttons, notifies via NOTIFY_AGENT_ASK, and enforces jitter + hourly cap across all 4 adapters',
        AC95.DEFAULT_CONFIG.safeMode === false &&
          AC95.DEFAULT_CONFIG.jitterMaxSec === 0 &&
          AC95.DEFAULT_CONFIG.hourlyCap === 0 &&
          normCfg100.safeMode === true &&
          normCfg100.jitterMaxSec === 60 &&
          normCfg100.hourlyCap === 500 &&
          carry100 && carry100.safeMode === true && carry100.jitterMaxSec === 12 && carry100.hourlyCap === 25 &&
          AC95.computeSafeJitterSec(0, () => 0.9) === 0 &&
          AC95.computeSafeJitterSec(10, () => 0.5) === 5 &&
          AC95.computeSafeJitterSec(120, () => 0.999) === 60 &&
          pruned100.length === 2 &&
          capOpen100.allowed === true &&
          capUnder100.allowed === true &&
          capFull100.allowed === false && capFull100.waitSeconds > 3580 && capFull100.waitSeconds <= 3600 &&
          actSend100 && actSend100.kind === 'prefill_draft' && actSend100.buttonKind === 'send' &&
          actSendRetry100 && actSendRetry100.kind === 'prefill_draft' &&
          actAllow100 && actAllow100.kind === 'highlight_button' && actAllow100.buttonKind === 'allow' &&
          actCont100 && actCont100.kind === 'highlight_button' && actCont100.buttonKind === 'continue' &&
          actConf100 && actConf100.kind === 'highlight_button' && actConf100.buttonKind === 'confirm' &&
          actRetry100 && actRetry100.kind === 'highlight_button' && actRetry100.buttonKind === 'retry' &&
          actAttach100 && actAttach100.kind === 'pause_only' &&
          actWait100 === null &&
          insTa100.ok === true && taMock100.value === 'Continue please' && !taEvents100.includes('keydown') && !taEvents100.includes('submit') &&
          insCe100.ok === true && ceMock100.textContent === 'Draft reply' && !ceEvents100.includes('keydown') && !ceEvents100.includes('submit') &&
          pillSafeSend100.label.includes('Rebound · Safe') && pillSafeSend100.shortState === 'Safe · Send' &&
          pillSafeAllow100.shortState === 'Safe · Allow' &&
          pillSafeOff100.label === 'Rebound · Safe OFF' &&
          allFourSafeAdapters100 &&
          acSrc94.includes('data-rebound-safe-mode') &&
          acSrc94.includes('data-rebound-safe-banner') &&
          acSrc94.includes('data-rebound-safe-dismiss') &&
          acSrc94.includes('data-rebound-safe-target') &&
          acSrc94.includes('data-rebound-jitter-max') &&
          acSrc94.includes('data-rebound-hourly-cap') &&
          acSrc94.includes('rebound_ac_safe_mode_v1:') &&
          acSrc94.includes('rebound_ac_jitter_max_v1:') &&
          acSrc94.includes('rebound_ac_hourly_cap_v1:') &&
          acSrc94.includes('rebound_ac_hourly_log_v1:') &&
          acSrc94.includes('autoSendIdleDraft: Boolean(state.autoSendIdleDraft && !state.safeMode)') &&
          acSrc94.includes("const effectiveMode = state.safeMode ? 'manual'") &&
          acSrc94.includes("notifyAgentAskIfNeeded('safe_allow'") &&
          acSrc94.includes("notifyAgentAskIfNeeded('safe_send'") &&
          acSrc94.includes("notifyAgentAskIfNeeded('safe_continue'"),
        'Mode Safe semi-automatique (Natif) audit'
      );

      // #101: Prevent Auto-Continue STOP from cutting off unexpectedly (tool-bridge identical_response, same-turn self-stagnation, media/voice Stop button false positives, Gemini turn-scoped detectErrorText, /u/0/ URL normalization)
      const makeStopBtn101 = (aria, txt, inTurn) => ({
        tagName: 'BUTTON',
        textContent: txt || '',
        disabled: false,
        isConnected: true,
        offsetParent: {},
        getBoundingClientRect: () => ({ width: 32, height: 32 }),
        getAttribute: k => (k === 'aria-label' ? aria : null),
        closest: sel => (inTurn && (String(sel).includes('model-response') || String(sel).includes('assistant-message')) ? {} : null),
        cloneNode: () => ({ textContent: txt || '', querySelectorAll: () => [] }),
        querySelector: () => null,
        querySelectorAll: () => [],
      });
      const fakeVoiceStop101 = makeStopBtn101('Arr\u00eater la lecture', '', false);
      const fakeDictateStop101 = makeStopBtn101('Stop listening', '', false);
      const fakeInTurnStop101 = makeStopBtn101('Stop response', '', true);
      const realGenStop101 = makeStopBtn101('Stop response', '', false);
      const falseStopDoc101 = {
        querySelectorAll: sel => (String(sel).includes('Stop') || String(sel).includes('Arr') ? [fakeVoiceStop101, fakeDictateStop101, fakeInTurnStop101] : []),
      };
      const realStopDoc101 = {
        querySelectorAll: sel => (String(sel).includes('Stop') || String(sel).includes('Arr') ? [fakeVoiceStop101, realGenStop101] : []),
      };
      const inTurnErrEl101 = {
        tagName: 'DIV',
        textContent: 'Something went wrong — try again',
        isConnected: true,
        offsetParent: {},
        getBoundingClientRect: () => ({ width: 180, height: 24 }),
        closest: sel => (String(sel).includes('model-response') ? {} : null),
      };
      const globalErrEl101 = {
        tagName: 'DIV',
        textContent: 'Something went wrong. Please try again.',
        isConnected: true,
        offsetParent: {},
        getBoundingClientRect: () => ({ width: 220, height: 28 }),
        closest: () => null,
      };
      const inTurnErrDoc101 = {
        querySelectorAll: sel => (String(sel).includes('alert') || String(sel).includes('error') ? [inTurnErrEl101] : []),
      };
      const globalErrDoc101 = {
        querySelectorAll: sel => (String(sel).includes('alert') || String(sel).includes('error') ? [inTurnErrEl101, globalErrEl101] : []),
      };
      const hostA101 = 'https://' + 'chat.example.test';
      ok(
        'Auto-Continue STOP guard blocks tool-bridge identical_response, same-turn self-stagnation, media/voice Stop false positives, in-turn Gemini errors, and /u/0/ URL drift',
        AC95.compareSemver(man97.version, '3.58.0') >= 0 &&
          AC95.compareSemver(AC95.AUTOCONTINUE_VERSION, '3.58.0') >= 0 &&
          AC95.isNonGenerationStopLabel('Arr\u00eater la lecture') === true &&
          AC95.isNonGenerationStopLabel('Stop listening') === true &&
          AC95.isNonGenerationStopLabel('Stop recording') === true &&
          AC95.isNonGenerationStopLabel('Stop response') === false &&
          AC95.isNonGenerationStopLabel('Arr\u00eater la g\u00e9n\u00e9ration') === false &&
          gm99.findStopButton(falseStopDoc101) === null &&
          gm99.findStopButton(realStopDoc101) === realGenStop101 &&
          cl99.findStopButton(falseStopDoc101) === null &&
          cl99.findStopButton(realStopDoc101) === realGenStop101 &&
          gm99.detectErrorText(inTurnErrDoc101) === '' &&
          gm99.detectErrorText(globalErrDoc101).includes('Something went wrong') &&
          AC95.isSameConversationUrl(hostA101 + '/u/0/app/abc123', hostA101 + '/app/abc123') === true &&
          AC95.isSameConversationUrl(hostA101 + '/', hostA101 + '/c/session-1') === true &&
          AC95.isSameConversationUrl(hostA101 + '/', hostA101 + '/s/session-2') === true &&
          acSrc94.includes('let lastActedTurnEl = null;') &&
          acSrc94.includes('lastTurn === lastActedTurnEl') &&
          acSrc94.includes('seenToolTurnKeys.add(turnKey);') &&
          acSrc94.includes('seenTurnKeys.add(turnKey);') &&
          acSrc94.includes('Transient tool-result submit retry'),
        'Auto-Continue unexpected STOP cutoff guard audit'
      );

      // #102: v3.58.1 DOM-identity turnKey under virtualized lists, flicker-safe lastActedTurnEl, DeepSeek icon-only Stop, verified submitPrompt & URL transitions
      const CA102 = require(path.join(EXT_DIR, 'chat-agent.js'));
      const caSrc102 = fs.readFileSync(path.join(EXT_DIR, 'chat-agent.js'), 'utf8');
      const resolveKey102 = AC95.createTurnKeyResolver();
      const virtNodeA = { id: 'turn-node-a' };
      const virtNodeB = { id: 'turn-node-b' };
      const pollText102 = '<rebound_call>{"project":"demo","tool":"job_status","arguments":{"id":"job-24"}}</rebound_call>';
      const keyA1 = resolveKey102(virtNodeA, 5, pollText102);
      const keyA2 = resolveKey102(virtNodeA, 4, pollText102);
      const keyB1 = resolveKey102(virtNodeB, 5, pollText102);
      const keyNull = resolveKey102(null, 5, pollText102);
      const dsStopRectBtn102 = {
        tagName: 'BUTTON',
        textContent: '',
        disabled: false,
        isConnected: true,
        offsetParent: {},
        getBoundingClientRect: () => ({ width: 32, height: 32 }),
        getAttribute: () => null,
        closest: () => null,
        cloneNode: () => ({ textContent: '', querySelectorAll: () => [] }),
        querySelectorAll: sel => (String(sel) === 'svg' ? [{
          querySelector: () => null,
          querySelectorAll: s => (String(s) === 'rect' ? [{ closest: () => null, getAttribute: () => '#ffffff' }] : []),
        }] : []),
      };
      const dsZone102 = {
        querySelector: () => null,
        querySelectorAll: sel => (String(sel).includes('button') ? [dsStopRectBtn102] : []),
      };
      const dsComp102 = {
        tagName: 'TEXTAREA',
        value: '',
        isConnected: true,
        offsetParent: {},
        getBoundingClientRect: () => ({ width: 400, height: 48, bottom: 700 }),
        getAttribute: () => null,
        closest: sel => (String(sel).includes('form') ? dsZone102 : null),
      };
      const dsStopDoc102 = {
        querySelectorAll: sel => (String(sel).includes('textarea') ? [dsComp102] : []),
      };
      // Verify DeepSeek submitPrompt confirms delivery (clears composer) and returns false if neither click nor Enter submits
      const makeDsSubmitDoc102 = (clearOnClick) => {
        const comp = {
          tagName: 'TEXTAREA',
          value: '',
          isConnected: true,
          offsetParent: {},
          getBoundingClientRect: () => ({ width: 400, height: 48, bottom: 700 }),
          getAttribute: () => null,
          closest: () => null,
          focus() {},
          dispatchEvent() {},
        };
        const btn = {
          tagName: 'BUTTON',
          textContent: '',
          disabled: false,
          isConnected: true,
          offsetParent: {},
          getBoundingClientRect: () => ({ width: 32, height: 32, right: 500 }),
          getAttribute: k => (k === 'aria-label' ? 'Send' : null),
          closest: () => null,
          cloneNode: () => ({ textContent: '', querySelectorAll: () => [] }),
          click() { if (clearOnClick) comp.value = ''; },
        };
        return {
          querySelector: () => null,
          querySelectorAll: sel => {
            const s = String(sel);
            if (s.includes('textarea')) return [comp];
            if (s.includes('Send')) return [btn];
            return [];
          },
        };
      };
      const dsSubmitOk102 = await ds98.submitPrompt(makeDsSubmitDoc102(true), 'Continue', { allowNonEmpty: true });
      const dsSubmitFail102 = await ds98.submitPrompt(makeDsSubmitDoc102(false), 'Continue', { allowNonEmpty: true });
      // Verify enhanceChatDom skips streaming last turn so dataset.reboundRawText is not frozen mid-stream
      const streamingTurn102 = {
        isConnected: true,
        dataset: {},
        textContent: '<rebound_call>{"tool":"job_status"}</rebound_call>',
        querySelector: () => null,
        querySelectorAll: () => [],
      };
      const enhStream102 = CA102.enhanceChatDom(
        { head: null, getElementById: () => null },
        {
          findUserTurns: () => [],
          findModelTurns: () => [streamingTurn102],
          isGenerating: () => true,
          extractTurnText: el => el.textContent,
        },
        { getTurnKey: resolveKey102 }
      );
      ok(
        'v3.58.1 fixes virtualized-DOM turnKey collisions, isGenerating flicker self-stagnation, DeepSeek icon-only Stop, verified submitPrompt, and extended URL transitions',
        AC95.compareSemver(man97.version, '3.58.1') >= 0 &&
          AC95.compareSemver(AC95.AUTOCONTINUE_VERSION, '3.58.1') >= 0 &&
          AC95.DEFAULT_CONFIG.maxAutoAllows >= 100 &&
          keyA1 === keyA2 &&
          keyA1 !== keyB1 &&
          keyA1.startsWith('el:') &&
          keyNull.startsWith('5:') &&
          ds98.findStopButton(dsStopDoc102) === dsStopRectBtn102 &&
          dsSubmitOk102.ok === true &&
          dsSubmitFail102.ok === false &&
          enhStream102.cardsRendered === 0 &&
          !streamingTurn102.dataset.reboundRawText &&
          AC95.isNewChatUrlTransition(hostA101 + '/a/chat', hostA101 + '/a/chat/s/uuid-99') === true &&
          AC95.isNewChatUrlTransition(hostA101 + '/projects/p1', hostA101 + '/chat/uuid-88') === true &&
          AC95.isNewChatUrlTransition(hostA101 + '/', hostA101 + '/app/abc123') === true &&
          acSrc94.includes('function isSameActedTurn(') &&
          acSrc94.includes('function markTurnActed(') &&
          acSrc94.includes('Transient attach-submit retry') &&
          acSrc94.includes('getTurnKey: makeTurnKey') &&
          caSrc102.includes('if (isStreamingNow && idx === modelTurns.length - 1) return;'),
        'v3.58.1 Auto-Continue stability & virtualized DOM turnKey audit'
      );

      // #103: v3.58.2 anti-flood frequency throttle ("Messages trop frequentes") progressive cooldown,
      // ephemeral toast recovery, saved tool-result resend & preventive tool-bridge pacing / polling backoff
      const ftFr103 = AC95.parseFrequencyThrottle('Messages trop fr\u00e9quentes. Veuillez r\u00e9essayer plus tard.', { streak: 0, nowMs: 1000 });
      const ftFrStreak2 = AC95.parseFrequencyThrottle('Messages trop fr\u00e9quentes. Veuillez r\u00e9essayer plus tard.', { streak: 2, nowMs: 1000 });
      const ftEnHint103 = AC95.parseFrequencyThrottle('You are sending messages too quickly. Please try again in 60 seconds.', { streak: 0, nowMs: 1000 });
      const ftZh103 = AC95.parseFrequencyThrottle('发送消息过于频繁，请稍后再试', { streak: 1, nowMs: 1000 });
      const ftIgnoreNormal103 = AC95.parseFrequencyThrottle('Here is how to configure rate limiting in nginx for your API.');
      const ftNotTransient103 = !AC95.isTransientErrorText('Messages trop fr\u00e9quentes. Veuillez r\u00e9essayer plus tard.');
      const dFreqWait103 = AC95.classifyTurnState(
        {
          isGenerating: false,
          hasAllowButton: false,
          hasContinueButton: false,
          hasConfirmButton: false,
          hasRetryButton: false,
          pendingUserTurn: true,
          errorText: '',
          lastTurnText: 'Messages trop fr\u00e9quentes. Veuillez r\u00e9essayer plus tard.',
          rateLimit: ftFr103,
        },
        { freqThrottleStreak: 2, freqThrottleCooldownElapsed: false, nowMs: 1000 }
      );
      const dFreqRecoverGhost103 = AC95.classifyTurnState(
        {
          isGenerating: false,
          hasAllowButton: false,
          hasContinueButton: false,
          hasConfirmButton: false,
          hasRetryButton: false,
          pendingUserTurn: true,
          errorText: '',
          lastTurnText: 'Previous assistant turn text',
          rateLimit: null,
        },
        { freqThrottleStreak: 1, freqThrottleCooldownElapsed: true, nowMs: 30000 }
      );
      const dFreqRecoverBtn103 = AC95.classifyTurnState(
        {
          isGenerating: false,
          hasAllowButton: false,
          hasContinueButton: false,
          hasConfirmButton: false,
          hasRetryButton: true,
          pendingUserTurn: false,
          errorText: '',
          lastTurnText: 'Messages trop fr\u00e9quentes. Veuillez r\u00e9essayer plus tard.',
          rateLimit: ftFr103,
        },
        { freqThrottleStreak: 1, freqThrottleCooldownElapsed: true, nowMs: 30000 }
      );
      const dFreqLimit103 = AC95.classifyTurnState(
        {
          isGenerating: false,
          hasAllowButton: false,
          hasContinueButton: false,
          hasConfirmButton: false,
          hasRetryButton: false,
          pendingUserTurn: false,
          errorText: '',
          lastTurnText: 'Messages trop fr\u00e9quentes. Veuillez r\u00e9essayer plus tard.',
          rateLimit: ftFr103,
        },
        { freqThrottleStreak: 5, freqThrottleCooldownElapsed: false, nowMs: 30000 }
      );
      const paceNormal103 = AC95.computeToolBridgePacingSec(
        [{ valid: true, tool: 'read_file' }],
        { mergedResults: [{ ok: true, text: 'file content' }], lastActionAt: 10000, nowMs: 11000 }
      );
      const pacePoll0 = AC95.computeToolBridgePacingSec(
        [{ valid: true, tool: 'job_status' }],
        { mergedResults: [{ ok: true, text: 'job-1 [running]' }], lastActionAt: 10000, nowMs: 11000, toolPollStreak: 0 }
      );
      const pacePoll2 = AC95.computeToolBridgePacingSec(
        [{ valid: true, tool: 'job_status' }],
        { mergedResults: [{ ok: true, text: 'job-1 [running]' }], lastActionAt: 10000, nowMs: 11000, toolPollStreak: 2 }
      );
      const paceAdaptive103 = AC95.computeToolBridgePacingSec(
        [{ valid: true, tool: 'read_file' }],
        { mergedResults: [{ ok: true, text: 'ok' }], lastActionAt: 10000, nowMs: 12000, adaptiveMinGapSec: 12 }
      );
      const dsThrottleSib103 = {
        tagName: 'DIV',
        textContent: 'Messages trop fr\u00e9quentes. Veuillez r\u00e9essayer plus tard.',
        isConnected: true,
        offsetParent: {},
        getBoundingClientRect: () => ({ width: 320, height: 24 }),
        closest: () => null,
      };
      const dsThrottleUser103 = {
        tagName: 'DIV',
        textContent: '<rebound_results>...</rebound_results>',
        isConnected: true,
        offsetParent: {},
        nextElementSibling: dsThrottleSib103,
        parentElement: null,
        getBoundingClientRect: () => ({ width: 320, height: 24 }),
        closest: () => null,
      };
      const dsThrottleDoc103 = {
        querySelector: () => null,
        querySelectorAll: sel => {
          const s = String(sel);
          if (s.includes('user')) return [dsThrottleUser103];
          return [];
        },
      };
      const dsDetectedThrottle103 = ds98.detectRateLimit(dsThrottleDoc103, 5000);
      ok(
        'v3.58.2 handles frequency-throttle notices (FR/EN/ZH) with progressive cooldown, ephemeral toast recovery, saved tool-result resend, and preventive anti-flood/polling pacing',
        AC95.compareSemver(man97.version, '3.58.2') >= 0 &&
          AC95.compareSemver(AC95.AUTOCONTINUE_VERSION, '3.58.2') >= 0 &&
          Boolean(ftFr103 && ftFr103.isFrequencyThrottle && ftFr103.waitSeconds === 25) &&
          Boolean(ftFrStreak2 && ftFrStreak2.waitSeconds === 90) &&
          Boolean(ftEnHint103 && ftEnHint103.waitSeconds === 65) &&
          Boolean(ftZh103 && ftZh103.waitSeconds === 45) &&
          ftIgnoreNormal103 === null &&
          ftNotTransient103 === true &&
          dFreqWait103.action === 'wait_rate_limit' &&
          dFreqWait103.isFrequencyThrottle === true &&
          dFreqWait103.delaySec === 90 &&
          dFreqRecoverGhost103.action === 'send_retry' &&
          dFreqRecoverGhost103.isThrottleRecovery === true &&
          dFreqRecoverBtn103.action === 'click_retry' &&
          dFreqRecoverBtn103.isThrottleRecovery === true &&
          dFreqLimit103.action === 'stop' &&
          dFreqLimit103.reason === 'frequency_throttle_limit (5)' &&
          paceNormal103.waitSeconds === 3 &&
          paceNormal103.isActivePolling === false &&
          pacePoll0.isActivePolling === true &&
          pacePoll0.waitSeconds === 9 &&
          pacePoll0.nextPollStreak === 1 &&
          pacePoll2.waitSeconds === 24 &&
          paceAdaptive103.waitSeconds === 10 &&
          Boolean(dsDetectedThrottle103 && dsDetectedThrottle103.isFrequencyThrottle) &&
          acSrc94.includes('lastToolResultPayload') &&
          acSrc94.includes('waitedThrottleKey') &&
          acSrc94.includes('adaptiveMinGapSec') &&
          acSrc94.includes('computeToolBridgePacingSec('),
        JSON.stringify({
          ftFr103,
          ftFrStreak2,
          ftEnHint103,
          ftZh103,
          dFreqWait103,
          dFreqRecoverGhost103,
          dFreqRecoverBtn103,
          dFreqLimit103,
          paceNormal103,
          pacePoll0,
          pacePoll2,
          paceAdaptive103,
          dsDetectedThrottle103,
        })
      );

      // #104: v3.58.3 stuck-in-"Live" watchdog + DeepSeek/Qwen sidebar loader & alert filters
      const wdGenStart = AC95.evaluateStuckLiveWatchdog(
        { mode: 'generating', isGenerating: true, hasStopButton: false, turnCount: 2, userCount: 2, lastTurnLen: 120, lastTurnHash: 'abc' },
        { mode: '', lastDomSig: '', sinceMs: 0 },
        { nowMs: 1000, noStopStaleMs: 25000 }
      );
      const wdGenStillWithStop = AC95.evaluateStuckLiveWatchdog(
        { mode: 'generating', isGenerating: true, hasStopButton: true, turnCount: 2, userCount: 2, lastTurnLen: 120, lastTurnHash: 'abc' },
        { mode: 'generating', lastDomSig: '2:2:120:abc:1', sinceMs: 1000 },
        { nowMs: 90000, noStopStaleMs: 25000 }
      );
      const wdGenUnstuck = AC95.evaluateStuckLiveWatchdog(
        { mode: 'generating', isGenerating: true, hasStopButton: false, turnCount: 2, userCount: 2, lastTurnLen: 120, lastTurnHash: 'abc' },
        wdGenStart.tracker,
        { nowMs: 27000, noStopStaleMs: 25000 }
      );
      const wdPendingStart = AC95.evaluateStuckLiveWatchdog(
        { mode: 'pending_user', isGenerating: false, hasStopButton: false, turnCount: 1, userCount: 2, lastTurnLen: 80, lastTurnHash: 'xyz' },
        { mode: '', lastDomSig: '', sinceMs: 0 },
        { nowMs: 1000, pendingUserStaleMs: 35000 }
      );
      const wdPendingUnstuck = AC95.evaluateStuckLiveWatchdog(
        { mode: 'pending_user', isGenerating: false, hasStopButton: false, turnCount: 1, userCount: 2, lastTurnLen: 80, lastTurnHash: 'xyz' },
        wdPendingStart.tracker,
        { nowMs: 37000, pendingUserStaleMs: 35000 }
      );
      const wdActedStart = AC95.evaluateStuckLiveWatchdog(
        { mode: 'acted_turn', isGenerating: false, pendingUserTurn: false, hasStopButton: false, turnCount: 3, userCount: 3, lastTurnLen: 200, lastTurnHash: 'h3' },
        { mode: '', lastDomSig: '', sinceMs: 0 },
        { nowMs: 1000, actedTurnStaleMs: 20000 }
      );
      const wdActedUnstuck = AC95.evaluateStuckLiveWatchdog(
        { mode: 'acted_turn', isGenerating: false, pendingUserTurn: false, hasStopButton: false, turnCount: 3, userCount: 3, lastTurnLen: 200, lastTurnHash: 'h3' },
        wdActedStart.tracker,
        { nowMs: 22000, actedTurnStaleMs: 20000 }
      );
      const dsSidebarSpinner = {
        offsetParent: {},
        getBoundingClientRect: () => ({ width: 20, height: 20 }),
        closest: sel => (String(sel).includes('sidebar') || String(sel).includes('nav') ? {} : null),
      };
      const dsSidebarDoc = {
        querySelector: () => null,
        querySelectorAll: sel => (String(sel).includes('ds-loading') ? [dsSidebarSpinner] : []),
      };
      const qwSidebarDoc = {
        querySelector: () => null,
        querySelectorAll: sel => (String(sel).includes('qwen-chat-loading') ? [dsSidebarSpinner] : []),
      };
      const dsAlertMsg = {
        textContent: 'Notice',
        closest: sel => (String(sel).includes('alert') ? {} : null),
        querySelector: () => null,
      };
      const dsEmptyMsg = { textContent: '   ', closest: () => null, querySelector: () => null };
      const dsFallbackDoc = {
        querySelectorAll: sel => (String(sel) === '.ds-message' ? [dsAlertMsg, dsEmptyMsg] : []),
      };
      ok(
        'v3.58.3 unstucks vignette from Live (stale generating/pending_user/acted_turn watchdog) and ignores sidebar loaders & alert nodes on DeepSeek/Qwen',
        AC95.compareSemver(man97.version, '3.58.3') >= 0 &&
          AC95.compareSemver(AC95.AUTOCONTINUE_VERSION, '3.58.3') >= 0 &&
          wdGenStart.action === 'keep' &&
          wdGenStillWithStop.action === 'keep' &&
          wdGenUnstuck.action === 'clear_stale_generating' &&
          wdPendingUnstuck.action === 'clear_stale_pending_user' &&
          wdActedUnstuck.action === 'clear_stale_acted_turn' &&
          ds98.isGenerating(dsSidebarDoc) === false &&
          qw98.isGenerating(qwSidebarDoc) === false &&
          ds98.findUserTurns(dsFallbackDoc).length === 0 &&
          acSrc94.includes('evaluateStuckLiveWatchdog('),
        JSON.stringify({ wdGenStart, wdGenStillWithStop, wdGenUnstuck, wdPendingUnstuck, wdActedUnstuck })
      );

      // #105: v3.58.4 DeepSeek & Qwen Thought-Bridge (forgotten call recovery, live reasoning probe, speculative read-only prefetch, live drift circuit-breaker, /handoff reasoning memory)
      const P105 = require(path.join(__dirname, 'extensions', 'aistudio-bridge', 'protocol.js'));
      const CA105 = require(path.join(__dirname, 'extensions', 'aistudio-bridge', 'chat-agent.js'));
      const readCallThought = [
        'First idea:',
        '<rebound_call>```json\n{"project":"app","tool":"read_file","arguments":{"path":"old.js"}}\n```</rebound_call>',
        'Actually let us inspect the real file:',
        '<rebound_call>```json\n{"project":"app","tool":"batch_read","arguments":{"calls":[{"tool":"read_file","arguments":{"path":"rust/src/aistudio.rs"}}]}}\n```</rebound_call>',
      ].join('\n');
      const recRead = CA105.recoverCallsFromThought('I will check the file now.', readCallThought, P105);
      const recWrite = CA105.recoverCallsFromThought(
        'Applying the patch now.',
        'Draft:\n<rebound_call>```json\n{"project":"app","tool":"edit_file","arguments":{"path":"a.js","old_text":"x","new_text":"y"}}\n```</rebound_call>',
        P105
      );
      const recReplyWins = CA105.recoverCallsFromThought(
        '<rebound_call>```json\n{"project":"app","tool":"git_status","arguments":{}}\n```</rebound_call>',
        readCallThought,
        P105
      );
      const recDoneSkipped = CA105.recoverCallsFromThought('All done.\n[REBOUND_DONE]', readCallThought, P105);

      const liveThoughtInfo = CA105.summarizeLiveThoughtActivity('Thinking... let us run read_file on rust/src/mcp_hub.rs to inspect session recovery.');
      const wdThoughtStart = AC95.evaluateStuckLiveWatchdog(
        { mode: 'generating', isGenerating: true, hasStopButton: false, turnCount: 1, userCount: 1, lastTurnLen: 0, lastTurnHash: '', thoughtLen: 40, thoughtHash: 't1' },
        { mode: '', lastDomSig: '', sinceMs: 0 },
        { nowMs: 1000, noStopStaleMs: 25000 }
      );
      const wdThoughtProgress = AC95.evaluateStuckLiveWatchdog(
        { mode: 'generating', isGenerating: true, hasStopButton: false, turnCount: 1, userCount: 1, lastTurnLen: 0, lastTurnHash: '', thoughtLen: 95, thoughtHash: 't2' },
        wdThoughtStart.tracker,
        { nowMs: 24000, noStopStaleMs: 25000 }
      );
      const wdThoughtStillFresh = AC95.evaluateStuckLiveWatchdog(
        { mode: 'generating', isGenerating: true, hasStopButton: false, turnCount: 1, userCount: 1, lastTurnLen: 0, lastTurnHash: '', thoughtLen: 95, thoughtHash: 't2' },
        wdThoughtProgress.tracker,
        { nowMs: 35000, noStopStaleMs: 25000 }
      );

      const specCandidates = CA105.extractSpeculativeReadCalls(
        '<rebound_call>```json\n{"project":"app","tool":"read_file","arguments":{"path":"src/main.rs"}}\n```</rebound_call>\n' +
        '<rebound_call>```json\n{"project":"app","tool":"write_file","arguments":{"path":"x.txt","content":"no"}}\n```</rebound_call>\n' +
        '<rebound_call>```json\n{"project":"app","tool":"code_intel","arguments":{"action":"restart"}}\n```</rebound_call>',
        P105
      );
      const prefCache = CA105.createSpeculativePrefetchCache({ ttlMs: 60000 });
      prefCache.markPending(specCandidates[0], 1000);
      const hadPending = prefCache.hasOrPending(specCandidates[0], 1200);
      prefCache.store(specCandidates[0], { ok: true, tool: 'read_file', text: 'fn main() {}', ms: 4 }, [], 1500);
      const prefHit = prefCache.consume(specCandidates[0], 2000);
      const prefMissAfterConsume = prefCache.consume(specCandidates[0], 2100);
      prefCache.store(specCandidates[0], { ok: true, tool: 'read_file', text: 'fn main() {}', ms: 4 }, [], 2200);
      const prefInv = prefCache.invalidateForWrite({ project: 'app', tool: 'edit_file', arguments: { path: 'src/main.rs' } });

      const driftHalluc = CA105.detectThoughtDrift(
        'Let me call it <rebound_call>{"project":"app","tool":"git_status","arguments":{}}</rebound_call>\n<rebound_results>ok</rebound_results> now I can continue.',
        { threadArmed: true, connectedProjects: 1, primaryProject: 'app' }
      );
      const driftAmnesia = CA105.detectThoughtDrift(
        'The user asked me to edit Cargo.toml. However, I do not have access to local files on the user disk, so I should ask them to paste it.',
        { threadArmed: true, connectedProjects: 1, primaryProject: 'app' }
      );
      const driftNormal = CA105.detectThoughtDrift(
        'Let me check rust/src/aistudio.rs via rebound-mcp to verify the exact struct fields before replying.',
        { threadArmed: true, connectedProjects: 1, primaryProject: 'app' }
      );
      const driftUnarmed = CA105.detectThoughtDrift(
        'I do not have access to local files on the user disk, so I should ask them to paste it.',
        { threadArmed: false, connectedProjects: 1, primaryProject: 'app' }
      );

      const memNote = CA105.extractThoughtMemoryForHandoff(
        'First I thought the bug was in CSS, but ruled out CSS because the SSE stream actually drops. Instead we should check rust/src/aistudio.rs for tx.is_closed().'
      );
      const handoffWithMem = CA105.buildHandoffPrompt({
        projects: [{ name: 'app' }],
        thoughtMemory: memNote,
      });

      const mkThoughtNode = txt => ({
        textContent: txt,
        closest: () => null,
        cloneNode: () => ({
          textContent: txt,
          querySelectorAll: () => [],
        }),
      });
      const dsThoughtNode = mkThoughtNode('Let me call <rebound_call>{"project":"app","tool":"git_status","arguments":{}}</rebound_call>');
      const dsMsgBox = {
        querySelectorAll: sel => (String(sel).includes('ds-think-content') ? [dsThoughtNode] : []),
      };
      const dsTurnEl = {
        querySelectorAll: () => [],
        closest: sel => (String(sel).includes('ds-message') ? dsMsgBox : null),
        previousElementSibling: null,
      };
      const dsThoughtDoc = {
        querySelectorAll: sel => (String(sel).includes('ds-think-content') ? [dsThoughtNode] : []),
      };
      const qwThoughtNode = mkThoughtNode('Qwen thought inspecting rust/src/mcp_hub.rs');
      const qwTurnEl = {
        querySelectorAll: sel => (String(sel).includes('think-content') ? [qwThoughtNode] : []),
        closest: () => null,
        previousElementSibling: null,
      };
      const dsExtractedThought = ds98.extractThoughtText(dsTurnEl, dsThoughtDoc);
      const qwExtractedThought = qw98.extractThoughtText(qwTurnEl, null);

      ok(
        'v3.58.4 DeepSeek/Qwen Thought-Bridge recovers forgotten calls safely (read-only auto, write approval), tracks live thought activity, prefetches read-only calls, detects drift & keeps /handoff memory',
        AC95.compareSemver(man97.version, '3.58.4') >= 0 &&
          AC95.compareSemver(AC95.AUTOCONTINUE_VERSION, '3.58.4') >= 0 &&
          recRead.recovered === true &&
          recRead.allReadOnly === true &&
          recRead.requiresApproval === false &&
          recRead.calls.length === 1 &&
          recRead.calls[0].tool === 'batch_read' &&
          recWrite.recovered === true &&
          recWrite.allReadOnly === false &&
          recWrite.requiresApproval === true &&
          recReplyWins.recovered === false &&
          recDoneSkipped.recovered === false &&
          liveThoughtInfo.active === true &&
          liveThoughtInfo.mentionedTool === 'read_file' &&
          liveThoughtInfo.mentionedPath === 'rust/src/mcp_hub.rs' &&
          liveThoughtInfo.summary.includes('mcp_hub.rs') &&
          wdThoughtProgress.action === 'keep' &&
          wdThoughtStillFresh.action === 'keep' &&
          specCandidates.length === 1 &&
          specCandidates[0].tool === 'read_file' &&
          hadPending === true &&
          Boolean(prefHit && prefHit.result && prefHit.result.prefetched === true) &&
          prefMissAfterConsume === null &&
          prefInv === 1 &&
          driftHalluc.drifted === true &&
          driftHalluc.kind === 'hallucinated_results' &&
          driftAmnesia.drifted === true &&
          driftAmnesia.kind === 'tool_amnesia' &&
          driftNormal.drifted === false &&
          driftUnarmed.drifted === false &&
          memNote.includes('ruled out CSS') &&
          handoffWithMem.includes('Recent reasoning notes') &&
          dsExtractedThought.includes('<rebound_call>') &&
          qwExtractedThought.includes('mcp_hub.rs') &&
          acSrc94.includes('recoverCallsFromThought(') &&
          acSrc94.includes('maybeSpeculativePrefetchFromThought(') &&
          acSrc94.includes('maybeInterruptThoughtDrift('),
        JSON.stringify({ recRead, recWrite, liveThoughtInfo, specCandidates, driftHalluc, driftAmnesia, memNote })
      );

      // #106: v3.59.1 enabling Auto manually at 98%-100% quota sends the 1-shot wrap-up prompt instead of immediately turning OFF
      const at100Snap = {
        isGenerating: false,
        lastTurnText: '\u00c9tape termin\u00e9e, pr\u00eat pour la suite. [REBOUND_WAIT:5s]',
        usageQuota: { pct: 100, source: 'gemini_5h', detail: '5h=100% (7d=48%)' },
        contextPct: 100,
        connectorHints: '@Rebound Mcp/video-of-trois',
      };
      const stEnableWrap100 = AC95.classifyTurnState(at100Snap, {
        consecutiveCount: 0,
        maxConsecutive: 50,
        continueMode: 'until_done',
        autoWrapUpEnabled: true,
        autoWrapUpPct: 95,
        sessionWrapUpSent: false,
        justEnabled: true,
      });
      const stAfterWrap100 = AC95.classifyTurnState(at100Snap, {
        consecutiveCount: 1,
        maxConsecutive: 50,
        continueMode: 'until_done',
        autoWrapUpEnabled: true,
        autoWrapUpPct: 95,
        sessionWrapUpSent: true,
        justEnabled: false,
      });
      const stUnattended100 = AC95.classifyTurnState(at100Snap, {
        consecutiveCount: 1,
        maxConsecutive: 50,
        continueMode: 'until_done',
        autoWrapUpEnabled: true,
        autoWrapUpPct: 95,
        sessionWrapUpSent: false,
        justEnabled: false,
      });
      const wrapPrompt100 = AC95.buildContinuationPrompt(
        at100Snap,
        { maxConsecutive: 50, autoWrapUpEnabled: true, autoWrapUpPct: 95 },
        1
      );
      ok(
        'v3.59.1 enabling Auto at 98%-100% quota sends 1-shot wrap-up instead of silently turning OFF, then stops after wrap-up while unattended >=98% still hard-stops',
        AC95.compareSemver(man97.version, '3.59.1') >= 0 &&
          AC95.compareSemver(AC95.AUTOCONTINUE_VERSION, '3.59.1') >= 0 &&
          stEnableWrap100.state === 'needs_wrap_up' &&
          stEnableWrap100.action === 'send_prompt' &&
          stEnableWrap100.isWrapUp === true &&
          stEnableWrap100.reason.includes('quota_wrap_up_on_enable') &&
          stAfterWrap100.state === 'wrap_up_done' &&
          stAfterWrap100.action === 'stop' &&
          stUnattended100.state === 'quota_exhausted' &&
          stUnattended100.action === 'stop' &&
          /Cl\u00f4ture auto de session.*100% >= 95%/i.test(wrapPrompt100) &&
          wrapPrompt100.includes('@Rebound Mcp/video-of-trois'),
        JSON.stringify({ stEnableWrap100, stAfterWrap100, stUnattended100, wrapPrompt100 })
      );

      // #107: v3.60.0 Account Shield (critical suspension/CAPTCHA hard-stop, platform pacing, bell jitter, shared guard & Safe Mode escalation)
      const now107 = new Date(2026, 11, 25, 19, 40, 0).getTime();
      const riskDsFr107 = AC95.parseAccountRiskBanner(
        "En raison d'infraction aux politiques d'utilisation, votre compte a \u00e9t\u00e9 suspendu jusqu'au d\u00e9cembre 26, 2026 19:32. Si vous avez des questions, veuillez Nous contacter.",
        now107
      );
      const riskCaptcha107 = AC95.parseAccountRiskBanner('Verify you are human - Cloudflare Turnstile security check', now107);
      const riskUnusual107 = AC95.parseAccountRiskBanner('Unusual activity detected on your account. Please wait.', now107);
      const riskNormal107 = AC95.parseAccountRiskBanner('All unit tests passed and build is clean.', now107);
      const decRisk107 = AC95.classifyTurnState(
        {
          isGenerating: false,
          hasRetryButton: true,
          errorText: '',
          lastTurnText: '',
          accountRisk: riskDsFr107,
        },
        { nowMs: now107 }
      );
      const polDsBal107 = AC95.getAccountShieldPolicy('deepseek', 'balanced');
      const polDsCaut107 = AC95.getAccountShieldPolicy('deepseek', 'cautious');
      const polDsFree107 = AC95.getAccountShieldPolicy('deepseek', 'free');
      const bellMid107 = AC95.computeBellJitterSec(3, 8, () => 0.5);
      const paceDs107 = AC95.computeToolBridgePacingSec(
        [{ valid: true, tool: 'read_file' }],
        {
          adapterId: 'deepseek',
          shieldProfile: 'balanced',
          payloadChars: 12288,
          mergedResults: [{ ok: true, text: 'x'.repeat(12288) }],
          lastActionAt: now107 - 2000,
          nowMs: now107,
          rng: () => 0.5,
        }
      );
      const paceDsPoll107 = AC95.computeToolBridgePacingSec(
        [{ valid: true, tool: 'job_status' }],
        {
          adapterId: 'deepseek',
          shieldProfile: 'balanced',
          mergedResults: [{ ok: true, text: 'job-1 [running]' }],
          lastActionAt: now107 - 1000,
          nowMs: now107,
          toolPollStreak: 0,
          rng: () => 0,
        }
      );
      const budgetRed107 = AC95.evaluateAccountShieldBudget(
        [now107 - 10000, now107 - 20000],
        [now107 - 120000, now107 - 30000],
        'deepseek',
        'balanced',
        now107
      );
      const budgetLockFree107 = AC95.evaluateAccountShieldBudget(
        [],
        [],
        'deepseek',
        'free',
        now107,
        { lockedUntilMs: now107 + 3600000, lockReason: 'account_suspended' }
      );
      const dsSuspNode107 = {
        tagName: 'DIV',
        children: [],
        textContent: "En raison d'infraction aux politiques d'utilisation, votre compte a \u00e9t\u00e9 suspendu jusqu'au d\u00e9cembre 26, 2026 19:32.",
        isConnected: true,
        offsetParent: {},
        getBoundingClientRect: () => ({ width: 520, height: 64 }),
        closest: () => null,
      };
      const dsSuspDoc107 = {
        querySelectorAll: sel => (String(sel) === 'main div' ? [dsSuspNode107] : []),
      };
      const domRisk107 = ds98.detectAccountRisk(dsSuspDoc107, now107);
      const bgSrc107 = fs.readFileSync(path.join(__dirname, 'extensions', 'aistudio-bridge', 'background.js'), 'utf8');
      const caSrc107 = fs.readFileSync(path.join(__dirname, 'extensions', 'aistudio-bridge', 'chat-agent.js'), 'utf8');
      ok(
        'v3.60.0 Account Shield detects suspension/CAPTCHA/unusual-activity banners (with unlock date), enforces platform-calibrated pacing/budgets/Safe escalation & shares guard across extension/Rust',
        AC95.compareSemver(man97.version, '3.60.0') >= 0 &&
          AC95.compareSemver(AC95.AUTOCONTINUE_VERSION, '3.60.0') >= 0 &&
          Boolean(riskDsFr107 && riskDsFr107.critical && riskDsFr107.kind === 'account_suspended' && riskDsFr107.untilLabel === '2026-12-26 19:32' && riskDsFr107.lockedUntilMs > now107) &&
          Boolean(riskCaptcha107 && riskCaptcha107.critical && riskCaptcha107.kind === 'captcha_challenge') &&
          Boolean(riskUnusual107 && riskUnusual107.critical && riskUnusual107.kind === 'unusual_activity') &&
          riskNormal107 === null &&
          decRisk107.state === 'account_risk' &&
          decRisk107.action === 'stop' &&
          polDsBal107.maxConcurrentTabs === 1 &&
          polDsBal107.cap10m === 12 &&
          polDsBal107.cap60m === 45 &&
          polDsBal107.minGapSec === 9 &&
          polDsCaut107.minGapSec > polDsBal107.minGapSec &&
          polDsFree107.cap60m === 0 &&
          bellMid107 >= 3 && bellMid107 <= 8 &&
          paceDs107.payloadDelaySec === 3 &&
          paceDs107.waitSeconds >= 13 &&
          paceDsPoll107.isActivePolling === true &&
          paceDsPoll107.waitSeconds >= 22 &&
          budgetRed107.temperature === 'red' &&
          budgetRed107.escalateSafeMode === true &&
          budgetLockFree107.locked === true &&
          budgetLockFree107.allowed === false &&
          Boolean(domRisk107 && domRisk107.kind === 'account_suspended') &&
          bgSrc107.includes('ACCOUNT_GUARD_REPORT_RISK') &&
          caSrc107.includes('MINIMIZE ROUND-TRIPS'),
        JSON.stringify({ riskDsFr107, riskCaptcha107, decRisk107, paceDs107, paceDsPoll107, budgetRed107, budgetLockFree107, domRisk107 })
      );

      // 108. v3.61.0 Worker Auto-Continue awareness, partial tool-call cap detection, compact prompts, context-anchored follow-ups, amnesia recovery & verified extension invocation
      const partialCapText108 = "PARTIEL (plafond d'appels outils atteint) -- 2 fichiers modifi\u00e9s, tests restants.";
      const stPartialCap108 = AC95.classifyTurnState(
        { isGenerating: false, lastTurnText: partialCapText108 },
        { consecutiveCount: 1, maxConsecutive: 10, continueMode: 'cues_only' }
      );
      const contCompactFr108 = AC95.buildContinuationPrompt({ lastTurnText: '\u00c9tape 1 termin\u00e9e.' }, { promptPreset: 'dev' }, 2);
      const contCompactEn108 = AC95.buildContinuationPrompt({ lastTurnText: 'Step 1 done.' }, { promptPreset: 'general' }, 2);
      const swarmPrompt108 = PWR.buildSwarmWorkerPrompt({ role: 'Worker-2', project: 'demo', task: 'Fix tests' }, 'Ship');
      const turnWithRemaining108 = [
        "Point d'\u00e9tape interm\u00e9diaire -- limite d'appels d'outils atteinte.",
        'Reste \u00e0 ex\u00e9cuter d\u00e8s le tour suivant :',
        '1. Lire visuellement les 14 planches 10 ips via read_file.',
        '2. \u00c9couter les 7 .wav via read_file.',
        '3. R\u00e9diger RAPPORT-QA-V20.md puis \u00e9mettre [REBOUND_DONE].',
        '(En attente de relance pour poursuivre.)',
      ].join('\n');
      const anchoredCont108 = AC95.buildContinuationPrompt({ lastTurnText: turnWithRemaining108 }, { promptPreset: 'dev' }, 1);
      const amnesiaReply108 = "Aucun contexte ni t\u00e2che en cours n'est pr\u00e9sent dans cette session : il n'y a aucun historique d'ex\u00e9cution.\n\n[REBOUND_ASK]";
      const stAmnesiaFirst108 = AC95.classifyTurnState(
        { isGenerating: false, lastTurnText: amnesiaReply108, turnCount: 2 },
        { consecutiveCount: 1, maxConsecutive: 12, continueMode: 'until_done', amnesiaRecoveryCount: 0, hasPriorContext: true }
      );
      const stAmnesiaSecond108 = AC95.classifyTurnState(
        { isGenerating: false, lastTurnText: amnesiaReply108, turnCount: 3 },
        { consecutiveCount: 2, maxConsecutive: 12, continueMode: 'until_done', amnesiaRecoveryCount: 1, hasPriorContext: true }
      );
      const recoveryPrompt108 = AC95.buildContinuationPrompt(
        {
          lastTurnText: amnesiaReply108,
          connectorHints: '@Rebound Mcp/video-of-trois',
          initialUserPrompt: 'You said @Rebound Mcp/video-of-trois Execute QA Bench V20 mission until [REBOUND_DONE].',
          previousSubstantiveReply: turnWithRemaining108,
        },
        { promptPreset: 'dev', isContextRecovery: true },
        2
      );
      ok(
        'v3.61.0 catches PARTIEL tool-call cap, anchors remaining steps, recovers once from model context amnesia, keeps continuation prompts compact & verifies extension EXT_WAIT_READY/EXT_SEND_PROMPT',
        AC95.hasExplicitContinueCue(partialCapText108) === true &&
          AC95.hasExplicitCompletionCue(partialCapText108) === false &&
          stPartialCap108.action === 'send_prompt' &&
          contCompactFr108.length < 280 &&
          contCompactEn108.length < 260 &&
          anchoredCont108.includes('Lire visuellement les 14 planches 10 ips') &&
          AC95.isContextAmnesiaReply(amnesiaReply108) === true &&
          stAmnesiaFirst108.action === 'send_prompt' &&
          stAmnesiaFirst108.isContextRecovery === true &&
          stAmnesiaFirst108.reason === 'context_amnesia_recovery' &&
          stAmnesiaSecond108.action === 'stop' &&
          stAmnesiaSecond108.reason === 'needs_user_input' &&
          recoveryPrompt108.startsWith('@Rebound Mcp/video-of-trois Reprise avec rappel de contexte') &&
          recoveryPrompt108.includes('Lire visuellement les 14 planches 10 ips') &&
          AC95.isStaleAutoContinueText(recoveryPrompt108, '', '', []) === true &&
          swarmPrompt108.includes('Auto-Continue is active') &&
          swarmPrompt108.includes('per-turn tool-call cap') &&
          bgSrc107.includes("type === 'EXT_WAIT_READY'") &&
          bgSrc107.includes('submitVerified') &&
          bgSrc107.includes('textConfirmed') &&
          bgSrc107.includes('https://chatgpt.com/*'),
        JSON.stringify({ stPartialCap108, lenFr: contCompactFr108.length, lenEn: contCompactEn108.length, stAmnesiaFirst108, stAmnesiaSecond108, anchoredLen: anchoredCont108.length, recHead: recoveryPrompt108.slice(0, 120) })
      );

      // 109. v3.62.0 DeepThink 1-Shot Brain (lastThought, thought awareness, Local 1-Shot mode, /pack, Apply Locally 0 reply)
      const acSrc109 = fs.readFileSync(path.join(EXT_DIR, 'autocontinue.js'), 'utf8');
      const bgSrc109 = fs.readFileSync(path.join(EXT_DIR, 'background.js'), 'utf8');
      const P109 = require(path.join(EXT_DIR, 'protocol.js'));
      const thoughtCall109 = '<rebound_call>\n```json\n{"project":"demo","tool":"edit_file","arguments":{"path":"src/app.rs","old_text":"a","new_text":"b"}}\n```\n</rebound_call>';
      const recBlockedDefault109 = CA95.recoverCallsFromThought('Summary ready.\n[REBOUND_DONE]', thoughtCall109, P109);
      const recAllowedLocal109 = CA95.recoverCallsFromThought('Summary ready.\n[REBOUND_DONE]', thoughtCall109, P109, { allowTerminalReply: true });
      const preLocal109 = CA95.buildCompactPreamble({ projects: [{ id: 'p1', name: 'demo', folder: 'D:/demo', connected: true }], toolsByProject: {}, mode: 'local_only' });
      const preStd109 = CA95.buildCompactPreamble({ projects: [{ id: 'p1', name: 'demo', folder: 'D:/demo', connected: true }], toolsByProject: {}, mode: 'full_auto' });
      const pack109 = CA95.buildOneShotPackPrompt({
        project: 'demo',
        folder: 'D:/demo',
        userTask: 'Fix null pointer',
        gitStatus: 'M src/app.rs',
        files: [{ path: 'src/app.rs', content: 'fn main() {}' }],
      });
      ok(
        'v3.62.0 enables DeepThink 1-Shot Brain (thought awareness, allowTerminalReply in local_only, /pack builder, Apply Locally 0 reply & EXT_READ_TAB lastThought)',
        recBlockedDefault109.recovered === false &&
          recAllowedLocal109.recovered === true &&
          recAllowedLocal109.calls.length === 1 &&
          recAllowedLocal109.calls[0].tool === 'edit_file' &&
          preLocal109.includes('Local 1-Shot mode') &&
          preLocal109.includes('reads BOTH your DeepThink/thinking trace and your final reply') &&
          preLocal109.includes('Apply Locally (0 reply)') &&
          preStd109.includes('Thought-Bridge also reads your DeepThink/thinking trace live') &&
          pack109.includes('Local 1-Shot DeepThink Pack') &&
          pack109.includes('### src/app.rs') &&
          pack109.includes('directly inside your thinking trace OR your final reply') &&
          Array.isArray(CA95.SLASH_COMMANDS) && CA95.SLASH_COMMANDS.some(c => c.cmd === '/pack') &&
          bgSrc109.includes("case 'BUILD_ONESHOT_PACK':") &&
          bgSrc109.includes('lastThought: lastChars(lastThought, limit)') &&
          acSrc109.includes("['local_only', 'Local 1-Shot']") &&
          acSrc109.includes('Apply Locally (0 reply)') &&
          acSrc109.includes('Pack 1-Shot'),
        JSON.stringify({ recBlockedDefault109: recBlockedDefault109.reason, recAllowedLocal109: recAllowedLocal109.reason, packLen: pack109.length })
      );

      // 110. v3.63.0 Firefox MV3 extension & Tampermonkey integration
      const ffManifest110 = JSON.parse(fs.readFileSync(path.join(EXT_DIR, 'manifest.firefox.json'), 'utf8'));
      const chromeManifest110 = JSON.parse(fs.readFileSync(path.join(EXT_DIR, 'manifest.json'), 'utf8'));
      const integrateSrc110 = fs.readFileSync(path.join(__dirname, 'interface', 'modules', 'integrate.js'), 'utf8');
      ok(
        'v3.63.0 provides Firefox MV3 manifest (Gecko background.scripts, no contentSettings), Firefox UA detection & Tampermonkey install UI',
        ffManifest110.manifest_version === 3 &&
          ffManifest110.version === chromeManifest110.version &&
          ffManifest110.browser_specific_settings &&
          ffManifest110.browser_specific_settings.gecko &&
          ffManifest110.browser_specific_settings.gecko.id === 'rebound-mcp-bridge@rebound-mcp.local' &&
          Array.isArray(ffManifest110.background && ffManifest110.background.scripts) &&
          ffManifest110.background.scripts.includes('protocol.js') &&
          ffManifest110.background.scripts.includes('background.js') &&
          !ffManifest110.permissions.includes('contentSettings') &&
          bgSrc109.includes("typeof importScripts === 'function'") &&
          bgSrc109.includes("return 'Firefox'") &&
          bgSrc109.includes("return 'LibreWolf'") &&
          bgSrc109.includes("return 'Zen'") &&
          integrateSrc110.includes('aistudio-open-firefox-ext-dir') &&
          integrateSrc110.includes('/api/userscript/rebound-mcp-bridge.user.js'),
        JSON.stringify({ ffVer: ffManifest110.version, bgScripts: ffManifest110.background && ffManifest110.background.scripts })
      );

      // 111. v3.63.1 new Chrome profile auto-boot & verify-tick self-remount
      const aistudioRs111 = fs.readFileSync(path.join(__dirname, 'rust', 'src', 'aistudio.rs'), 'utf8');
      ok(
        'v3.63.1 autoBoot retries when readyState!=loading without document.body and CDP verify tick self-remounts unmounted profile tabs',
        acSrc109.includes("else if (!document.body) {") &&
          acSrc109.includes("setTimeout(() => autoBoot(), 150);") &&
          aistudioRs111.includes("window.ReboundAutoContinue.autoBoot()") &&
          aistudioRs111.includes("window.__reboundAutoContinueMounted || window.__reboundAiStudioBridgeLoaded") &&
          aistudioRs111.includes("has_unattached_wanted_chromium_listener") &&
          aistudioRs111.includes("should_watcher_attach_endpoint"),
        'expected autoBoot retry and multi-profile watcher helpers'
      );

      // 112. v3.63.1 Gemini React/Base UI rate-limit banner ("01:03See usage" glued textContent, split spans, resetTime5h fallback & post-clear wrap-up)
      const now0008 = new Date(2026, 11, 27, 0, 8, 55).getTime();
      const rlGluedEn = AC95.parseRateLimitBanner('Limit reached · Resets at 01:03See usage', now0008);
      const rlGluedPm = AC95.parseRateLimitBanner('Limit reachedResets at 9:03 PMSee usage', new Date(2026, 11, 26, 18, 30, 0).getTime());
      const rlGluedFr = AC95.parseRateLimitBanner('Limite atteinte · R\u00e9initialisation \u00e0 01h03Voir l\u2019utilisation', now0008);
      const reset5hSec112 = Math.floor(new Date(2026, 11, 27, 1, 3, 0).getTime() / 1000);
      const stRlFallback5h = AC95.classifyTurnState(
        {
          isGenerating: false,
          lastTurnText: 'job-9 est toujours en cours. [REBOUND_WAIT:45s]',
          rateLimit: { limited: true, rawText: 'Limit reached', waitSeconds: 0, resetAtMs: 0, resetLabel: '' },
          usageQuota: { pct: 100, source: 'gemini_5h', detail: '5h=100% (7d=43%)', resetTime5h: reset5hSec112 },
          contextPct: 100,
        },
        { consecutiveCount: 3, maxConsecutive: 15, autoWrapUpEnabled: true, autoWrapUpPct: 90, sessionWrapUpSent: false, nowMs: now0008 }
      );
      const stAfterRlClear100 = AC95.classifyTurnState(
        {
          isGenerating: false,
          lastTurnText: 'job-9 est toujours en cours. [REBOUND_WAIT:45s]',
          rateLimit: null,
          usageQuota: { pct: 100, source: 'gemini_5h', detail: '5h=100% (7d=43%)', resetTime5h: reset5hSec112 },
          contextPct: 100,
        },
        { consecutiveCount: 3, maxConsecutive: 15, autoWrapUpEnabled: true, autoWrapUpPct: 90, sessionWrapUpSent: false, rateLimitCleared: true, nowMs: now0008 }
      );
      const makeMockEl112 = (tag, text, parent) => ({
        tagName: tag,
        textContent: text,
        innerText: '',
        parentElement: parent || null,
        isConnected: true,
        offsetWidth: 220,
        offsetHeight: 28,
        getBoundingClientRect: () => ({ width: 220, height: 28, top: 600, bottom: 628, left: 200, right: 420 }),
        closest: () => null,
        getAttribute: () => null,
        contains: () => false,
        querySelectorAll: () => [],
      });
      const outerCard112 = makeMockEl112('DIV', 'Limit reached · Resets at 01:03See usage Ask Gemini', null);
      const bannerRow112 = makeMockEl112('DIV', 'Limit reached · Resets at 01:03See usage', outerCard112);
      const leafLimit112 = makeMockEl112('SPAN', 'Limit reached', bannerRow112);
      const leafReset112 = makeMockEl112('SPAN', 'Resets at 01:03', bannerRow112);
      const formEl112 = makeMockEl112('FORM', 'Ask Gemini', outerCard112);
      const compEl112 = makeMockEl112('DIV', 'Ask Gemini', formEl112);
      compEl112.closest = sel => (String(sel).includes('form') ? formEl112 : null);
      bannerRow112.querySelectorAll = () => [leafLimit112, leafReset112];
      outerCard112.querySelectorAll = () => [leafLimit112, bannerRow112, leafReset112, formEl112, compEl112];
      formEl112.previousElementSibling = bannerRow112;
      const gemAdapter112 = AC95.getAdapterForHost('gemini.google.com');
      const fakeGemDetected112 = gemAdapter112 ? gemAdapter112.detectRateLimit({
        body: { tagName: 'BODY' },
        querySelectorAll(sel) {
          if (String(sel).includes('contenteditable') || String(sel).includes('textbox')) return [compEl112];
          return [];
        },
      }, now0008) : null;
      ok(
        'v3.63.1 rate-limit banner parses glued DOM text ("01:03See usage"), climbs split spans, falls back to resetTime5h instead of stopping Auto OFF, and sends 1-shot wrap-up after banner clears',
        Boolean(rlGluedEn && rlGluedEn.limited && rlGluedEn.resetLabel === '01:03' && rlGluedEn.waitSeconds > 3000) &&
          Boolean(rlGluedPm && rlGluedPm.limited && rlGluedPm.resetLabel === '21:03' && rlGluedPm.waitSeconds > 9000) &&
          Boolean(rlGluedFr && rlGluedFr.limited && rlGluedFr.resetLabel === '01:03' && rlGluedFr.waitSeconds > 3000) &&
          Boolean(fakeGemDetected112 && fakeGemDetected112.limited && fakeGemDetected112.resetLabel === '01:03' && fakeGemDetected112.waitSeconds > 3000) &&
          stRlFallback5h.state === 'rate_limit' &&
          stRlFallback5h.action === 'wait_rate_limit' &&
          stRlFallback5h.resetLabel === '01:03' &&
          stRlFallback5h.delaySec > 3000 &&
          stAfterRlClear100.state === 'needs_wrap_up' &&
          stAfterRlClear100.action === 'send_prompt' &&
          stAfterRlClear100.isWrapUp === true &&
          acSrc109.includes('resetTime5h: state.geminiUsage.resetTime5h || null') &&
          acSrc109.includes('state.rateLimitJustCleared = true') &&
          acSrc109.includes('applyGeminiUsageSample(cached[geminiAcct.dataKey], cached[geminiAcct.fetchTimeKey])'),
        JSON.stringify({ rlGluedEn, rlGluedPm, rlGluedFr, fakeGemDetected112, stRlFallback5h, stAfterRlClear100 })
      );

      // 113. v3.63.2 Gemini Web worker MCP connector binding + full head/tail/length prompt integrity in background.js
      const bgSrc113 = fs.readFileSync(path.join(__dirname, 'extensions', 'aistudio-bridge', 'background.js'), 'utf8');
      ok(
        'v3.63.2 background.js EXT_PROBE_TAB extracts Gemini mcpConnector chips and EXT_SEND_PROMPT binds @Rebound Mcp/... chip + verifies head/tail/length integrity',
        bgSrc113.includes('mcpConnector') &&
          bgSrc113.includes('[data-at-mention-chip]') &&
          bgSrc113.includes('connectorCandidates') &&
          bgSrc113.includes('connectorChipVerified') &&
          bgSrc113.includes('verifyTextIntegrity') &&
          bgSrc113.includes('tailOrderOk') &&
          bgSrc113.includes('minExpectedLen'),
        'missing Gemini Web MCP connector chip or prompt integrity checks in background.js'
      );
    }
  }

  await contentSafetyTests();
  // ---------------------------------------------------------------------------------------------
  // Auto-Continue safety: the real panel (autocontinue.js + chat-agent.js) mounted on a small DOM,
  // with a virtual clock. An action is never sent twice, nor into another conversation.
  // ---------------------------------------------------------------------------------------------
  async function autocontinueSafetyTests() {
    const realSetTimeout = global.setTimeout;
    const realSetImmediate = global.setImmediate;
    const realNow = Date.now;
    const GLOBAL_KEYS = ['document', 'window', 'location', 'localStorage', 'sessionStorage', 'MutationObserver',
      'CustomEvent', 'Event', 'InputEvent', 'ClipboardEvent', 'DataTransfer', 'Option', 'getComputedStyle', 'chrome', 'setTimeout', 'clearTimeout', 'setInterval', 'clearInterval'];
    const savedGlobals = GLOBAL_KEYS.map(k => [k, Object.getOwnPropertyDescriptor(global, k)]);
    const setGlobal = (k, value) => Object.defineProperty(global, k, { value, configurable: true, writable: true });

    // --- small DOM: tag, #id, .class, [attr], [attr=v], [attr*=v i], :not(...), descendants, comma lists ---
    const splitTop = (s, sep) => {
      const out = []; let depth = 0; let cur = ''; let quote = '';
      for (const c of s) {
        if (quote) { cur += c; if (c === quote) quote = ''; continue; }
        if (c === '"' || c === "'") quote = c;
        if (c === '[' || c === '(') depth += 1;
        if (c === ']' || c === ')') depth -= 1;
        if (!depth && c === sep) { if (cur.trim()) out.push(cur.trim()); cur = ''; } else cur += c;
      }
      if (cur.trim()) out.push(cur.trim());
      return out;
    };
    const matchCompound = (el, comp) => {
      const re = /^([a-zA-Z][\w-]*|\*)|#([\w-]+)|\.([\w-]+)|\[([\w-]+)(?:([*^$]?=)["']?([^"'\]]*)["']?(\s+i)?)?\]|:not\(([^)]*)\)|:[\w-]+/g;
      let m;
      while ((m = re.exec(comp))) {
        if (m[1]) { if (m[1] !== '*' && el.tagName !== m[1].toUpperCase()) return false; }
        else if (m[2]) { if (el.attrs.id !== m[2]) return false; }
        else if (m[3]) { if (!String(el.attrs.class || '').split(/\s+/).includes(m[3])) return false; }
        else if (m[4]) {
          let v = el.attrs[m[4]];
          if (v === undefined) return false;
          if (m[5]) {
            let w = m[6];
            if (m[7]) { v = v.toLowerCase(); w = w.toLowerCase(); }
            if (m[5] === '=' && v !== w) return false;
            if (m[5] === '*=' && !v.includes(w)) return false;
            if (m[5] === '^=' && !v.startsWith(w)) return false;
            if (m[5] === '$=' && !v.endsWith(w)) return false;
          }
        } else if (m[8] !== undefined && matchCompound(el, m[8])) return false;
      }
      return true;
    };
    const matchesSel = (el, sel) => splitTop(String(sel), ',').some(one => {
      const parts = splitTop(one.replace(/\s*>\s*/g, ' '), ' ');
      if (!matchCompound(el, parts[parts.length - 1])) return false;
      let p = el.parentElement;
      for (let i = parts.length - 2; i >= 0; i -= 1) {
        while (p && !matchCompound(p, parts[i])) p = p.parentElement;
        if (!p) return false;
        p = p.parentElement;
      }
      return true;
    });
    class El {
      constructor(tag, attrs, kids) {
        this.tagName = String(tag || 'div').toUpperCase();
        this.nodeType = 1;
        this.attrs = Object.assign({}, attrs);
        this.childNodes = [];
        this.parentElement = null;
        this.isConnected = true;
        this.dataset = {};
        this.style = { setProperty() {}, removeProperty() {} };
        this.listeners = {};
        this.value = '';
        this.offsetParent = {};
        this.classList = { add() {}, remove() {}, toggle() {}, contains: () => false };
        (kids || []).forEach(k => this.appendChild(k));
      }
      get id() { return this.attrs.id || ''; }
      set id(v) { this.attrs.id = String(v); }
      get className() { return this.attrs.class || ''; }
      set className(v) { this.attrs.class = String(v); }
      get children() { return this.childNodes.filter(k => k instanceof El); }
      get childElementCount() { return this.children.length; }
      get firstChild() { return this.childNodes[0] || null; }
      get parentNode() { return this.parentElement; }
      get textContent() { return this.childNodes.map(k => (k instanceof El ? k.textContent : k)).join(''); }
      set textContent(v) { this.childNodes = String(v) ? [String(v)] : []; }
      get innerText() { return this.textContent; }
      set innerText(v) { this.textContent = v; }
      get isContentEditable() { return this.attrs.contenteditable === 'true'; }
      appendChild(c) { this.childNodes.push(c); if (c instanceof El) { c.parentElement = this; c.isConnected = true; } return c; }
      append(...c) { c.forEach(x => (x instanceof El || typeof x === 'string') && this.appendChild(x)); }
      prepend(c) { this.childNodes.unshift(c); if (c instanceof El) c.parentElement = this; }
      insertBefore(c, ref) { const i = this.childNodes.indexOf(ref); if (i < 0) return this.appendChild(c); this.childNodes.splice(i, 0, c); c.parentElement = this; return c; }
      replaceChildren(...c) { this.childNodes = []; this.append(...c); }
      addEventListener(t, f) { (this.listeners[t] = this.listeners[t] || []).push(f); }
      removeEventListener() {}
      setAttribute(k, v) { this.attrs[k] = String(v); }
      getAttribute(k) { return this.attrs[k] === undefined ? null : this.attrs[k]; }
      hasAttribute(k) { return k in this.attrs; }
      removeAttribute(k) { delete this.attrs[k]; }
      attachShadow() { this.shadow = new El('shadow'); this.shadow.activeElement = null; return this.shadow; }
      all() { return this.children.flatMap(c => [c, ...c.all()]); }
      querySelectorAll(s) { return this.all().filter(e => matchesSel(e, s)); }
      querySelector(s) { return this.querySelectorAll(s)[0] || null; }
      matches(s) { return matchesSel(this, s); }
      closest(s) { for (let p = this; p; p = p.parentElement) if (matchesSel(p, s)) return p; return null; }
      contains(o) { for (let p = o; p; p = p.parentElement) if (p === this) return true; return false; }
      compareDocumentPosition() { return 4; }
      cloneNode() { const c = new El(this.tagName, this.attrs, this.childNodes.map(k => (k instanceof El ? k.cloneNode() : k))); c.value = this.value; return c; }
      replaceWith(n) { const p = this.parentElement; if (p) p.childNodes.splice(p.childNodes.indexOf(this), 1, n); }
      remove() { this.isConnected = false; if (this.parentElement) this.parentElement.childNodes = this.parentElement.childNodes.filter(k => k !== this); }
      dispatchEvent() { return true; }
      click() { (this.listeners.click || []).forEach(f => f({ isTrusted: true, stopPropagation() {}, preventDefault() {} })); }
      focus() {} select() {} blur() {} scrollIntoView() {}
      getBoundingClientRect() { return { left: 0, top: 0, right: 100, bottom: 20, width: 100, height: 20 }; }
      getClientRects() { return [1]; }
      find(pred) { return this.all().find(pred) || null; }
    }
    const h = (tag, attrs, ...kids) => new El(tag, attrs, kids);

    // --- virtual clock: timers run in order, instantly ---
    let nowMs = realNow();
    let timers = [];
    let timerId = 0;
    const flush = async () => { for (let i = 0; i < 4; i += 1) await new Promise(r => realSetImmediate(r)); };
    const addTimer = (fn, ms, every) => {
      timerId += 1;
      timers.push({ id: timerId, at: nowMs + Math.max(1, Number(ms) || 0), fn, every });
      return timerId;
    };
    const dropTimer = id => { timers = timers.filter(t => t.id !== id); };
    const advance = async ms => {
      const end = nowMs + ms;
      await flush();
      for (;;) {
        const next = timers.filter(t => t.at <= end).sort((a, b) => a.at - b.at || a.id - b.id)[0];
        if (!next) break;
        nowMs = Math.max(nowMs, next.at);
        if (next.every) next.at = nowMs + next.every; else dropTimer(next.id);
        next.fn();
        await flush();
      }
      nowMs = end;
    };

    const extDir = path.join(__dirname, 'extensions', 'aistudio-bridge');
    const ACS = require(path.join(extDir, 'autocontinue.js'));
    const CAS = require(path.join(extDir, 'chat-agent.js'));
    const savedConfig = { settleMs: ACS.DEFAULT_CONFIG.settleMs, cooldownMs: ACS.DEFAULT_CONFIG.cooldownMs };

    const mount = opts => {
      const o = opts || {};
      timers = [];
      const makeStore = init => {
        const data = Object.assign({}, init);
        return { data, getItem: k => (k in data ? data[k] : null), setItem: (k, v) => { data[k] = String(v); }, removeItem: k => { delete data[k]; } };
      };
      const local = makeStore(Object.assign({ 'rebound_ac_shield_profile_v1:fake': 'free' }, o.storage));
      const session = makeStore(o.session);
      const listeners = {};
      const body = new El('body');
      const html = new El('html', {}, [body]);
      const doc = {
        documentElement: html, body, head: null, hidden: false, readyState: 'complete', activeElement: null, title: '',
        createElement: t => { const x = new El(t); x.isConnected = false; return x; },
        getElementById: id => html.querySelector('#' + id),
        querySelectorAll: s => html.querySelectorAll(s), querySelector: s => html.querySelector(s),
        addEventListener(t, f) { (listeners[t] = listeners[t] || []).push(f); }, removeEventListener() {}, dispatchEvent() { return true; },
        execCommand: () => true,
      };
      const env = { sent: [], calls: [], body, local, session };
      setGlobal('document', doc);
      setGlobal('Option', class extends El { constructor(t, v) { super('option'); this.textContent = t; this.value = v; } });
      setGlobal('localStorage', local);
      setGlobal('sessionStorage', session);
      setGlobal('MutationObserver', class { observe() {} disconnect() {} });
      setGlobal('CustomEvent', class { constructor(t, i) { this.type = t; Object.assign(this, i); } });
      setGlobal('Event', global.CustomEvent);
      setGlobal('InputEvent', global.CustomEvent);
      setGlobal('getComputedStyle', () => ({ display: 'block', visibility: 'visible', opacity: '1' }));
      const go = href => { const u = new URL(href); setGlobal('location', { href, hostname: u.hostname, pathname: u.pathname, origin: u.origin, search: u.search }); };
      go(o.url || 'https://fake.test/c/a');
      env.go = go;
      setGlobal('window', {
        innerWidth: 1200, innerHeight: 800, addEventListener() {}, removeEventListener() {}, getComputedStyle: global.getComputedStyle,
        ReboundProtocol: P,
        __reboundCdpSend: async msg => { env.calls.push(msg); return o.bridge ? o.bridge(msg, env) : { ok: false }; },
      });
      if (o.chatAgent) window.ReboundChatAgent = CAS;
      Object.assign(window, o.window);
      Object.assign(ACS.DEFAULT_CONFIG, { settleMs: 60, cooldownMs: 50 });
      const turn = text => { const e = new El('div'); e.textContent = text; body.appendChild(e); return e; };
      env.turn = turn;
      env.turns = (o.turns || ['Step 1 done, I will continue with step 2 next.']).map(turn);
      env.users = (o.users || ['go']).map(turn);
      env.composer = body.appendChild(new El('textarea'));
      env.submits = 0;
      const adapter = Object.assign({
        matchesHost: host => host === 'fake.test', label: 'Fake',
        findModelTurns: () => env.turns, extractTurnText: e => e.textContent, findUserTurns: () => env.users,
        findComposer: () => env.composer, findContinueButton: () => null, findRetryButton: () => null,
        detectErrorText: () => '', isGenerating: () => false,
        submitPrompt: async (d, text) => {
          env.submits += 1;
          if (env.failSubmits > 0) { env.failSubmits -= 1; return { ok: false, reason: 'composer busy' }; }
          env.sent.push(text);
          return { ok: true };
        },
      }, o.adapter ? o.adapter(env) : {});
      ACS.registerAdapter('fake', adapter);
      env.failSubmits = o.failSubmits || 0;
      ACS.autoBoot();
      env.ctl = window.__reboundAutoContinueControl;
      env.state = () => env.ctl.getState();
      env.host = html.querySelector('#rebound-autocontinue-host');
      env.shadow = env.host.shadow;
      env.drawer = () => env.shadow.find(x => x.className === 'drawer');
      env.openDrawer = () => { if (env.drawer().hidden) env.shadow.find(x => /\bpill\b/.test(x.className)).click(); };
      env.button = label => env.shadow.find(e => e.tagName === 'BUTTON' && e.textContent === label);
      env.logLines = () => { env.openDrawer(); const log = env.shadow.find(x => x.className === 'log'); return log ? log.children.map(c => c.textContent) : []; };
      env.logText = () => env.logLines().join('\n');
      env.fire = (type, extra) => {
        const ev = Object.assign({ isTrusted: true, prevented: false,
          preventDefault() { this.prevented = true; }, stopPropagation() {}, stopImmediatePropagation() {} }, extra);
        (listeners[type] || []).forEach(f => f(ev));
        return ev;
      };
      env.key = extra => env.fire('keydown', Object.assign({ key: 'Enter', target: env.composer }, extra));
      env.executions = () => env.calls.filter(c => c.type === 'EXECUTE_CALLS');
      return env;
    };

    const only = process.env.REBOUND_SAFETY_ONLY || '';
    const test = async (name, run) => {
      if (only && !name.startsWith(only + ' ')) return;
      let detail = '';
      try { detail = await run(); } catch (err) { detail = 'threw: ' + (err && err.stack ? err.stack.split('\n').slice(0, 3).join(' | ') : err); }
      try { if (typeof window !== 'undefined' && window.__reboundAutoContinueUnmount) window.__reboundAutoContinueUnmount(); } catch { /* torn down */ }
      timers = [];
      ok('Auto-Continue safety: ' + name, !detail, detail);
    };
    // Returns '' when every expectation holds, otherwise the list of what was seen instead.
    const expect = checks => Object.entries(checks)
      .filter(([, [got, want]]) => JSON.stringify(got) !== JSON.stringify(want))
      .map(([k, [got, want]]) => `${k}: got ${JSON.stringify(got)}, want ${JSON.stringify(want)}`)
      .join('; ');
    const CALL = (tool, args) => `<rebound_call>{"project":"demo","tool":"${tool}","arguments":${JSON.stringify(args || {})}}</rebound_call>`;
    const toolReply = msg => (msg.type === 'EXECUTE_CALLS'
      ? { ok: true, results: msg.calls.map(c => ({ ok: true, tool: c.tool, text: 'r' })), formatted: '<rebound_results>ok</rebound_results>' }
      : { ok: false });
    const heldTool = () => {
      const held = {};
      held.bridge = msg => (msg.type === 'EXECUTE_CALLS' ? new Promise(r => { held.release = () => r(toolReply(msg)); }) : { ok: false });
      return held;
    };
    const toolAdapter = () => ({ supportsToolBridge: true });
    const attachBridge = msg => (msg.type === 'READ_PROJECT_FILES_FOR_ATTACH' ? { ok: true, items: [{}] } : { ok: false });

    try {
      setGlobal('setTimeout', (fn, ms, ...a) => addTimer(() => fn(...a), ms));
      setGlobal('clearTimeout', dropTimer);
      setGlobal('setInterval', (fn, ms) => addTimer(fn, ms, Math.max(1, Number(ms) || 1)));
      setGlobal('clearInterval', dropTimer);
      Date.now = () => nowMs;

      // --- H2 / M9: a tool never runs twice because its result could not be sent ---
      await test('H2 a tool executed just before the hourly cap is not executed again when the cap frees up', async () => {
        const e = mount({
          turns: [CALL('undo_change')], adapter: toolAdapter, bridge: toolReply,
          storage: { 'rebound_ac_hourly_cap_v1:fake': '1', 'rebound_ac_hourly_log_v1:fake': JSON.stringify([nowMs - 3000000]) },
        });
        e.ctl.configure({ enabled: true });
        await advance(6000);
        const capped = { runs: e.executions().length, sent: e.sent.length };
        await advance(720000);
        return expect({ 'runs while capped': [capped.runs, 1], 'sent while capped': [capped.sent, 0], 'runs in total': [e.executions().length, 1], 'results sent': [e.sent.length, 1] });
      });
      await test('H2 a refused submit resends the result without running the tool again', async () => {
        const e = mount({ turns: [CALL('run_command')], adapter: toolAdapter, bridge: toolReply, failSubmits: 1 });
        e.ctl.configure({ enabled: true });
        await advance(20000);
        return expect({ runs: [e.executions().length, 1], 'results sent': [e.sent.filter(t => t.includes('rebound_results')).length, 1] });
      });
      await test('H2 normal use: a tool runs once and its result is sent once', async () => {
        const e = mount({ turns: [CALL('read_file')], adapter: toolAdapter, bridge: toolReply });
        e.ctl.configure({ enabled: true });
        await advance(20000);
        return expect({ runs: [e.executions().length, 1], sent: [e.sent.length, 1], on: [e.state().enabled, true] });
      });

      // --- H3: Auto stays bound to its conversation ---
      await test('H3 opening an old chat from a blank page pauses Auto and sends nothing there', async () => {
        const e = mount({ url: 'https://fake.test/app', turns: [], users: [] });
        e.ctl.configure({ enabled: true });
        await advance(400);
        e.go('https://fake.test/app/old-chat');
        e.users = [e.turn('old question')];
        e.turns = [e.turn('Here is part 1 of the old answer, I will continue with part 2.')];
        await advance(8000);
        return expect({ on: [e.state().enabled, false], 'sent into the old chat': [e.sent.length, 0] });
      });
      await test('H3 normal use: a thread created by sending from the blank page keeps Auto on', async () => {
        const e = mount({ url: 'https://fake.test/app', turns: [], users: [] });
        e.ctl.configure({ enabled: true });
        await advance(400);
        e.composer.value = 'Do the work';
        e.key();
        e.composer.value = '';
        await advance(300);
        e.go('https://fake.test/app/new-chat');
        e.users = [e.turn('Do the work')];
        await advance(6000);
        e.turns = [e.turn('Step 1 done, I will continue with step 2 next.')];
        await advance(8000);
        return expect({ on: [e.state().enabled, true], 'continuation sent': [e.sent.length > 0, true] });
      });
      await test('H3 normal use: a slow new thread (URL changes after the answer started) keeps Auto on', async () => {
        const e = mount({ url: 'https://fake.test/app', turns: [], users: [] });
        e.ctl.configure({ enabled: true });
        await advance(400);
        e.users = [e.turn('Do the work')];
        await advance(20000);
        e.go('https://fake.test/app/new-chat');
        await advance(2000);
        return expect({ on: [e.state().enabled, true] });
      });

      // --- H4 / H6: STOP or a conversation change cancels what was in flight ---
      await test('H4 STOP while a tool runs sends nothing afterwards and says so', async () => {
        const held = heldTool();
        const e = mount({ turns: [CALL('read_file')], adapter: toolAdapter, bridge: held.bridge });
        e.ctl.configure({ enabled: true });
        await advance(3000);
        e.button('STOP').click();
        held.release();
        await advance(20000);
        return expect({ on: [e.state().enabled, false], sent: [e.sent.length, 0], 'reason in the log': [/not sent/i.test(e.logText()), true] });
      });
      await test('H4 STOP during the pause before sending cancels the send', async () => {
        const e = mount({ turns: [CALL('read_file')], adapter: toolAdapter, bridge: toolReply, storage: { 'rebound_ac_shield_profile_v1:fake': 'cautious' } });
        e.ctl.configure({ enabled: true });
        for (let i = 0; i < 40 && !e.executions().length; i += 1) await advance(100);
        await advance(300);
        const before = e.sent.length;
        e.button('STOP').click();
        await advance(60000);
        return expect({ 'sent before STOP': [before, 0], 'sent after STOP': [e.sent.length, 0], runs: [e.executions().length, 1] });
      });
      await test('H4 STOP while files upload sends nothing afterwards', async () => {
        let release = null;
        const e = mount({
          turns: ['Here it is.\n[REBOUND_ATTACH:a.png]'], bridge: attachBridge,
          adapter: () => ({ attachFiles: () => new Promise(r => { release = () => r({ attached: 1, via: 'x' }); }) }),
        });
        e.ctl.configure({ enabled: true });
        await advance(4000);
        const uploading = Boolean(release);
        e.button('STOP').click();
        if (release) release();
        await advance(20000);
        return expect({ 'upload started': [uploading, true], on: [e.state().enabled, false], sent: [e.sent.length, 0] });
      });
      await test('H6 a conversation change while a tool runs never sends the result into the other chat', async () => {
        const held = heldTool();
        const e = mount({ turns: [CALL('read_file')], adapter: toolAdapter, bridge: held.bridge });
        e.ctl.configure({ enabled: true });
        await advance(3000);
        e.go('https://fake.test/c/other');
        e.turns = [e.turn('Another conversation, finished. [REBOUND_DONE]')];
        held.release();
        await advance(20000);
        return expect({ runs: [e.executions().length, 1], 'sent into the other chat': [e.sent.length, 0] });
      });
      await test('H6 a conversation change while files upload never sends into the other chat', async () => {
        let release = null;
        const e = mount({
          turns: ['Here it is.\n[REBOUND_ATTACH:a.png]'], bridge: attachBridge,
          adapter: () => ({ attachFiles: () => new Promise(r => { release = () => r({ attached: 1, via: 'x' }); }) }),
        });
        e.ctl.configure({ enabled: true });
        await advance(4000);
        e.go('https://fake.test/c/other');
        e.turns = [e.turn('Another conversation, finished. [REBOUND_DONE]')];
        if (release) release();
        await advance(20000);
        return expect({ 'sent into the other chat': [e.sent.length, 0] });
      });
      await test('H6 normal use: approving a tool by hand with Auto OFF still runs it and sends the result', async () => {
        const e = mount({ turns: [CALL('write_file')], adapter: toolAdapter, bridge: toolReply, storage: { 'rebound_chat_mode_v1:fake': 'manual' } });
        e.ctl.configure({ enabled: true });
        await advance(3000);
        e.button('STOP').click();
        e.openDrawer();
        const btn = e.shadow.find(b => b.tagName === 'BUTTON' && /^(approve|run|execute)/i.test(b.textContent));
        const off = e.state().enabled;
        if (btn) btn.click();
        await advance(20000);
        return expect({ 'approve button': [Boolean(btn), true], 'Auto before': [off, false], runs: [e.executions().length, 1], sent: [e.sent.length, 1] });
      });

      await test('H6 a tool call left waiting for approval is not run from another conversation', async () => {
        const e = mount({ turns: [CALL('write_file')], adapter: toolAdapter, bridge: toolReply, storage: { 'rebound_chat_mode_v1:fake': 'manual' } });
        e.ctl.configure({ enabled: true });
        await advance(3000);
        e.button('STOP').click();
        e.go('https://fake.test/c/other');
        e.turns = [e.turn('Another conversation, finished. [REBOUND_DONE]')];
        e.openDrawer();
        const btn = e.button('Approve & Run');
        if (btn) btn.click();
        await advance(20000);
        return expect({ 'approve button': [Boolean(btn), true], runs: [e.executions().length, 0], sent: [e.sent.length, 0] });
      });
      await test('H6 a first message being armed is not sent into a conversation opened meanwhile', async () => {
        let release = null;
        const e = mount({
          url: 'https://fake.test/app', chatAgent: true, turns: [], users: [], adapter: toolAdapter,
          bridge: m => (m.type === 'GET_STATE' ? new Promise(r => { const prev = release; release = () => { if (prev) prev(); r({ ok: true, state: { projects: [{ id: 'p', name: 'demo', enabled: true, connected: true }], toolsByProject: {} } }); }; }) : { ok: false }),
        });
        await advance(50);
        if (release) release();
        e.composer.value = 'Do the work';
        // The project list is still loading when Enter is pressed.
        const ev = e.key();
        e.go('https://fake.test/app/old-chat');
        if (release) release();
        await advance(5000);
        return expect({ intercepted: [ev.prevented, true], 'sent into the old chat': [e.sent.length, 0] });
      });

      // --- H14 / H15: only a real notice locks the account ---
      const page = (...kids) => { const doc = h('html', {}, h('body', {}, ...kids)); doc.hidden = false; doc.documentElement = doc; doc.body = doc.children[0]; setGlobal('document', doc); return doc; };
      const RISKY = {
        claude: 'Why does Claude say "your account has been suspended"? Help me write an appeal.',
        gemini: 'Add a captcha step: the user must complete the security check before signup',
        deepseek: 'My server logs show "unusual activity detected" from your account, explain',
        qwen: 'The login page shows "account locked" after five failures, explain',
      };
      const TURNS = {
        gemini: [['div', { 'data-testid': 'user-prompt-bubble' }], ['div', { 'data-testid': 'model-response' }]],
        claude: [['div', { 'data-testid': 'user-message' }], ['div', { 'data-testid': 'assistant-message' }]],
        deepseek: [['div', { class: 'ds-user-message' }], ['div', { class: 'ds-assistant-message' }]],
        qwen: [['div', { class: 'chat-user-message' }], ['div', { class: 'response-message-content' }]],
      };
      for (const id of Object.keys(RISKY)) {
        await test(`H14 ${id}: text typed in the composer never raises an account alert`, async () => {
          const doc = page(h('main', {}, h('form', {}, h('div', { contenteditable: 'true', role: 'textbox', class: 'ql-editor' }, h('p', {}, RISKY[id])))));
          const hit = ACS.ADAPTERS.get(id).detectAccountRisk(doc, nowMs);
          return expect({ kind: [hit && hit.kind, null] });
        });
        await test(`H15 ${id}: a question or an answer about bans or captchas never raises an account alert`, async () => {
          const [[ut, ua], [mt, ma]] = TURNS[id];
          const doc = page(h('main', {}, h('div', {}, h(ut, ua, h('p', {}, RISKY[id])), h(mt, ma, h('p', {}, RISKY[id])))));
          const hit = ACS.ADAPTERS.get(id).detectAccountRisk(doc, nowMs);
          return expect({ kind: [hit && hit.kind, null] });
        });
        await test(`H15 ${id}: a real suspension notice or captcha dialog still raises the alert`, async () => {
          const [[ut, ua], [mt, ma]] = TURNS[id];
          const talk = () => h('div', {}, h(ut, ua, h('p', {}, 'Hello')), h(mt, ma, h('p', {}, 'Hi, how can I help?')));
          const composer = () => h('form', {}, h('div', { contenteditable: 'true', role: 'textbox' }, h('p', {}, 'draft')));
          const kind = (...kids) => { const r = ACS.ADAPTERS.get(id).detectAccountRisk(page(...kids), nowMs); return r && r.kind; };
          return expect({
            alert: [kind(h('main', {}, talk(), h('div', { role: 'alert' }, 'Your account has been suspended due to a policy violation.'), composer())), 'account_suspended'],
            'plain block': [kind(h('main', {}, talk(), h('div', {}, h('span', {}, 'Your account has been suspended.')), composer())), 'account_suspended'],
            'block shared with the composer': [kind(h('main', {}, talk(), h('div', {}, 'Your account has been suspended.', composer()))), 'account_suspended'],
            'captcha dialog': [kind(h('main', {}, talk(), composer()), h('div', { role: 'dialog' }, 'Verify you are human', h('input', { type: 'text' }))), 'captcha_challenge'],
            'alert inside the answer': [kind(h('main', {}, h('div', {}, h(ut, ua, 'Hello'), h(mt, ma, h('div', { role: 'alert' }, 'Your account has been suspended.'))), composer())), 'account_suspended'],
          });
        });
      }
      await test('H15 an ordinary answer mentioning a captcha or a locked account is not an account risk', async () => {
        const state = t => ACS.classifyTurnState({ lastTurnText: t, turnCount: 2 }, { nowMs }).state;
        return expect({
          captcha: [state('Added the captcha: users must now complete the captcha before signup. [REBOUND_DONE]') === 'account_risk', false],
          locked: [state('The login page now shows "Account locked" after 5 failures. [REBOUND_DONE]') === 'account_risk', false],
          'real notice as an error': [ACS.classifyTurnState({ lastTurnText: 'ok', errorText: 'Your account has been suspended.' }, { nowMs }).state, 'account_risk'],
        });
      });
      await test('H15 panel: an answer about bans keeps Auto working, a real notice stops it', async () => {
        const e = mount({ turns: ['The login page now shows "Account locked" after 5 failures. Next I will add the test.'] });
        e.ctl.configure({ enabled: true });
        await advance(8000);
        const talk = { on: e.state().enabled, sent: e.sent.length > 0 };
        window.__reboundAutoContinueUnmount();
        const r = mount({ adapter: () => ({ detectAccountRisk: () => ACS.parseAccountRiskBanner('Your account has been suspended.', nowMs) }) });
        r.ctl.configure({ enabled: true });
        await advance(8000);
        return expect({ 'on after the answer': [talk.on, true], 'continued': [talk.sent, true], 'on after a real notice': [r.state().enabled, false], 'sent after a real notice': [r.sent.length, 0] });
      });

      // --- H16: an answer that talks about rate limits is an answer ---
      await test('H16 an answer about rate limits is not a flood notice', async () => {
        const dec = t => ACS.classifyTurnState({ lastTurnText: t, turnCount: 2 }, { nowMs }).action;
        return expect({
          done: [dec('Fixed the rate limit handling. [REBOUND_DONE]'), 'stop'],
          'done (fr)': [dec("J'ai corrig\u00e9 la gestion du rate limit. [REBOUND_DONE]"), 'stop'],
          'http 429': [dec('The client now retries on "too many requests", I will continue with the tests.') === 'wait_rate_limit', false],
          'title': [dec('Rate limit handling is in place, I will continue with the tests.') === 'wait_rate_limit', false],
        });
      });
      await test('H16 a real flood notice shown as the answer is still recognised', async () => {
        const dec = t => ACS.classifyTurnState({ lastTurnText: t, turnCount: 2 }, { nowMs }).action;
        return expect({
          fr: [dec('Messages trop fr\u00e9quentes. Veuillez r\u00e9essayer plus tard.'), 'wait_rate_limit'],
          en: [dec('You are sending messages too quickly. Please try again in 60 seconds.'), 'wait_rate_limit'],
          exceeded: [dec('Rate limit exceeded. Please try again later.'), 'wait_rate_limit'],
          zh: [dec('\u53d1\u9001\u6d88\u606f\u8fc7\u4e8e\u9891\u7e41\uff0c\u8bf7\u7a0d\u540e\u518d\u8bd5'), 'wait_rate_limit'],
        });
      });
      for (const id of Object.keys(TURNS)) {
        await test(`H16 ${id}: the last answer or the draft about rate limits does not pause Auto`, async () => {
          const [[ut, ua], [mt, ma]] = TURNS[id];
          const answer = page(h('main', {}, h(ut, ua, 'Fix it'), h(mt, ma, h('p', {}, 'Fixed the rate limit handling. [REBOUND_DONE]'))));
          const a = ACS.ADAPTERS.get(id).detectRateLimit(answer, nowMs);
          const draft = page(h('main', {}, h(ut, ua, 'Hello'), h(mt, ma, h('p', {}, 'Hi.')), h('form', {}, h('div', { contenteditable: 'true', role: 'textbox' }, h('p', {}, 'Handle HTTP 429 too many requests')))));
          const d = ACS.ADAPTERS.get(id).detectRateLimit(draft, nowMs);
          return expect({ answer: [a && a.reason, null], draft: [d && d.reason, null] });
        });
      }

      // --- H17: "Confirm" is only an approval inside a tool request ---
      const dialog = (text, ...labels) => h('div', { role: 'dialog' }, h('p', {}, text), h('div', {}, ...labels.map(l => h('button', {}, l))));
      for (const id of ['claude', 'gemini']) {
        const pick = d => {
          const [[ut, ua], [mt, ma]] = TURNS[id];
          const b = ACS.ADAPTERS.get(id).findAllowButton(page(h('main', {}, h(ut, ua, 'x'), h(mt, ma, 'y')), d));
          return b && b.textContent;
        };
        await test(`H17 ${id}: an ordinary confirmation dialog is never confirmed automatically`, async () => expect({
          payment: [pick(dialog('Your plan will renew at 200 USD per month.', 'Cancel', 'Confirm')), null],
          deletion: [pick(dialog('Delete 3 files? This cannot be undone.', 'Cancel', 'Confirm')), null],
          app: [pick(dialog('Leave this app and lose your changes?', 'Annuler', 'Accepter')), null],
        }));
        await test(`H17 ${id}: normal use, a tool request is still approved`, async () => expect({
          confirm: [pick(dialog('Claude wants to use the tool read_file from rebound-mcp', 'Cancel', 'Confirm')), 'Confirm'],
          fr: [pick(dialog("Autoriser l'outil read_file du connecteur Rebound ?", 'Refuser', 'Accepter')), 'Accepter'],
          allow: [pick(dialog('Gemini would like to read a file', 'Deny', 'Allow')), 'Allow'],
          once: [pick(dialog('Use write_file?', 'Deny', 'Allow once')), 'Allow once'],
        }));
      }

      // --- H18: a protocol tag quoted in an explanation is not an order ---
      await test('H18 a mention of the attach or extract tag in prose does nothing', async () => expect({
        extract: [ACS.parseExtractDirectives("Termin\u00e9. Je n'ai pas eu besoin de [REBOUND_EXTRACT] ici. [REBOUND_DONE]"), null],
        attach: [ACS.parseAttachDirectives('Pour joindre un fichier, le protocole pr\u00e9voit [REBOUND_ATTACH: chemin/fichier.png] en fin de r\u00e9ponse. Voil\u00e0. [REBOUND_DONE]'), null],
        'attach (en)': [ACS.parseAttachDirectives('The protocol also has [REBOUND_ATTACH: path] but I did not need it.\n\nAll done. [REBOUND_DONE]'), null],
      }));
      await test('H18 normal use: tags closing the answer are obeyed, several at once included', async () => expect({
        two: [(ACS.parseAttachDirectives('Here they are.\n[REBOUND_ATTACH: a.png]\n[REBOUND_ATTACH: b.png]\n[REBOUND_CONTINUE]') || {}).paths, ['a.png', 'b.png']],
        inline: [(ACS.parseAttachDirectives('Please attach the diagram [REBOUND_ATTACH: docs/arch.png]') || {}).paths, ['docs/arch.png']],
        extract: [(ACS.parseExtractDirectives('Image ready.\n[REBOUND_EXTRACT: out/pic.png]\n[REBOUND_DONE]') || {}).outputDir, 'out'],
      }));

      // --- H19: the user's own staged file is never sent for them ---
      await test('H19 a file the user staged but did not send is never sent by an automatic attachment', async () => {
        let own = false;
        const files = [{ id: 1, path: 'shot.png', kind: 'file' }];
        const e = mount({
          turns: ['Task complete.\n[REBOUND_ATTACH:shot.png]'], storage: { rebound_ac_autosend_draft_v1: '0' },
          adapter: () => ({ hasComposerAttachment: () => true, attachFiles: async () => { own = true; return { attached: 1, via: 'x' }; } }),
          bridge: msg => (msg.type === 'GET_AUTOCONTINUE_GROUND_TRUTH'
            ? { ok: true, groundTruth: { connectedServers: 1, servers: [{ port: 1, name: 'demo', connected: true, pendingAttachments: files }], pendingAttachments: files } }
            : attachBridge(msg)),
        });
        e.ctl.configure({ enabled: true });
        await advance(20000);
        return expect({ 'files added to the user draft': [own, false], sent: [e.sent.length, 0] });
      });

      // --- H20: Enter that validates an IME composition is not a send ---
      await test('H20 Enter during an IME composition is left to the page', async () => {
        const e = mount({
          chatAgent: true, turns: [], users: [], adapter: toolAdapter,
          bridge: m => (m.type === 'GET_STATE' ? { ok: true, state: { projects: [{ id: 'p', name: 'demo', enabled: true, connected: true }], toolsByProject: {} } } : { ok: false }),
        });
        await advance(500);
        e.composer.value = 'nihao';
        const composing = e.key({ isComposing: true, keyCode: 229 });
        await advance(3000);
        const during = { prevented: composing.prevented, sent: e.sent.length };
        const final = e.key({ isComposing: false, keyCode: 13 });
        await advance(3000);
        return expect({ prevented: [during.prevented, false], sent: [during.sent, 0], 'the final Enter still arms the chat': [final.prevented, true] });
      });


      // --- M5: the anti-duplicate key belongs to one conversation ---
      await test('M5 the anti-duplicate key differs between chats and survives a reload of the same chat', async () => {
        const run = async (url, users) => {
          const e = mount({ url, users, turns: [CALL('write_file', { path: 'a.txt', content: 'x' })], adapter: toolAdapter, bridge: toolReply });
          e.ctl.configure({ enabled: true });
          await advance(8000);
          window.__reboundAutoContinueUnmount();
          const call = e.executions()[0];
          return call ? P.buildIdempotencyKey(call.turnId, 0, 'write_file', call.calls[0].arguments) : 'not run';
        };
        const a1 = await run('https://fake.test/c/a');
        const a2 = await run('https://fake.test/c/a');
        const b = await run('https://fake.test/c/b');
        const other = await run('https://fake.test/c/a', ['go again']);
        return expect({ ran: [a1 === 'not run', false], 'same chat after a reload': [a2 === a1, true], 'other chat': [b === a1, false], 'same call after another message': [other === a1, false] });
      });

      // --- M6: only the site's own "Continue" under the answer is clicked ---
      for (const id of ['claude', 'deepseek', 'qwen']) {
        await test(`M6 ${id}: a "Continue" button outside the answer is never clicked`, async () => {
          const [[ut, ua], [mt, ma]] = TURNS[id];
          const btn = () => h('button', {}, 'Continue');
          const pick = (inTurn, underTurn, ...outside) => {
            const b = ACS.ADAPTERS.get(id).findContinueButton(page(
              h('main', {}, h('div', {}, h(ut, ua, 'x'), h(mt, ma, 'Answer', ...inTurn), ...underTurn), h('form', {}, h('textarea', {}))), ...outside));
            return Boolean(b);
          };
          return expect({
            'advert dialog': [pick([], [], h('div', { role: 'dialog' }, 'Upgrade to Pro', btn())), false],
            'side menu': [pick([], [], h('aside', {}, btn())), false],
            'floating banner': [pick([], [], h('div', { class: 'promo' }, 'New plan', btn())), false],
            'inside the answer': [pick([btn()], []), true],
            'under the answer': [pick([], [h('div', {}, btn())]), true],
          });
        });
      }

      // --- M7: only our own text counts as an old automatic message ---
      await test('M7 a message of the user that starts like an automatic one is never replaced', async () => {
        const stale = t => ACS.isStaleAutoContinueText(t, 'Continue.', '', []);
        return expect({
          question: [stale('Continue right where you left off, but first answer me: why did you delete the file?'), false],
          'question (fr)': [stale("Continue exactement l\u00e0 o\u00f9 tu t'es arr\u00eat\u00e9, mais d'abord explique-moi l'erreur"), false],
          edited: [stale('Continue (auto-continue #2): pick up where you left off, but do NOT delete the database, I changed my mind'), false],
          'edited at the end': [stale(`${ACS.buildContinuationPrompt({ lastTurnText: 'Step 1 done.' }, {}, 2)} And do not touch the database.`), false],
          harness: [stale('/rebound-harness pour le projet X, corrige le bug de connexion'), false],
          closing: [stale('Cl\u00f4ture auto de session : attends, ne committe pas encore, je veux relire'), false],
          footer: [stale('[Auto-Continue active: end with [REBOUND_DONE] when finished.] but wait for my answer first'), false],
        });
      });
      await test('M7 normal use: every automatic message left in the composer is still recognised', async () => {
        const stale = t => ACS.isStaleAutoContinueText(t, '', '', []);
        const build = (text, cfg, snap) => ACS.buildContinuationPrompt(Object.assign({ lastTurnText: text }, snap), cfg || {}, 2);
        const en = 'Step 1 done, I will continue.'; const fr = "\u00c9tape 1 termin\u00e9e, je continue la suite des fichiers.";
        const all = {};
        for (const [lang, text] of [['en', en], ['fr', fr]]) {
          all[`default ${lang}`] = build(text);
          all[`dev ${lang}`] = build(text, { promptPreset: 'dev' });
          all[`bridge ${lang}`] = build(text, { toolBridgeArmed: true });
          all[`next step ${lang}`] = build(text, {}, { groundTruth: { nextStep: 'write the tests' } });
          all[`remaining ${lang}`] = build(`${text}\n- [ ] write the tests\n- [ ] update the docs`);
          all[`open block ${lang}`] = build(`${text}\n\`\`\`js\nconst a = 1;`);
          all[`wrap-up ${lang}`] = build(text, { maxConsecutive: 2 });
          all[`wrap-up context ${lang}`] = build(text, {}, { contextPct: 95 });
          all[`wrap-up quota ${lang}`] = build(text, {}, { usageQuota: { pct: 95, source: 'gemini_5h' } });
          all[`wrap-up banner ${lang}`] = build(text, {}, { usageQuota: { pct: 95, source: 'claude_banner' } });
          all[`recovery ${lang}`] = build(text, { isContextRecovery: true }, { initialUserPrompt: 'Fix it' });
          all[`attached ${lang}`] = ACS.buildAttachmentFollowUpPrompt(['a.png', 'b c.png'], { isFrench: lang === 'fr' });
          all[`extracted ${lang}`] = ACS.buildExtractionFollowUpPrompt(['out/a.png'], { isFrench: lang === 'fr' });
        }
        all.harness = ACS.buildHarnessCommandPrompt('demo');
        all.twice = `${all['default en']}\n${all['default en']}`;
        all.joined = `${all['default fr']}${all['default fr']}`;
        return Object.entries(all).filter(([, t]) => !stale(t)).map(([k, t]) => `${k} not recognised: ${t.slice(0, 160)}`).join('; ');
      });

      // --- M8: the closing instruction is never added to the user's request ---
      await test('M8 a queued message sent near the limit does not get the closing instruction', async () => {
        let busy = false; let pct = 10;
        const e = mount({ adapter: () => ({ isGenerating: () => busy, detectUsageWarning: () => ({ matched: true, pct, rawText: `You have used ${pct}% of your limit` }) }) });
        e.ctl.configure({ enabled: true });
        await advance(8000);
        e.sent.length = 0;
        busy = true; pct = 95;
        e.turns.push(e.turn('Step 2 done, I will continue with step 3 next.'));
        await advance(2000);
        e.composer.value = 'Also add tests';
        e.key();
        busy = false;
        for (let i = 0; i < 100 && !e.sent.length; i += 1) await advance(100);
        e.composer.value = '';
        const first = e.sent[0] || '';
        return expect({ 'sent first': [first.startsWith('Also add tests'), true], 'closing instruction added': [/wrap-up|new work/i.test(first), false], 'Auto protocol kept': [first.includes('[REBOUND_DONE]'), true] });
      });

      await test('M9 an answer that grows while its result waits is not run again', async () => {
        const e = mount({
          turns: [CALL('run_command')], adapter: toolAdapter, bridge: toolReply,
          storage: { 'rebound_ac_hourly_cap_v1:fake': '1', 'rebound_ac_hourly_log_v1:fake': JSON.stringify([nowMs - 3000000]) },
        });
        e.ctl.configure({ enabled: true });
        await advance(6000);
        e.turns[0].textContent += '\nThe rest of the answer.';
        await advance(720000);
        return expect({ runs: [e.executions().length, 1], 'results sent': [e.sent.length, 1] });
      });

      // --- M10: files attached, message refused: only the message is retried ---
      await test('M10 a refused message after an attachment is retried without attaching again', async () => {
        let staged = 0;
        const e = mount({
          turns: ['Here it is.\n[REBOUND_ATTACH:a.png]'], bridge: attachBridge, failSubmits: 1, storage: { rebound_ac_autosend_draft_v1: '0' },
          adapter: env => ({ attachFiles: async () => { staged += 1; return { attached: 1, via: 'x' }; }, hasComposerAttachment: () => staged > 0 && !env.sent.length }),
        });
        e.ctl.configure({ enabled: true });
        await advance(20000);
        return expect({ 'files attached': [staged, 1], sent: [e.sent.length, 1] });
      });

      // --- M11: a removed panel is silent ---
      await test('M11 a removed panel sends nothing', async () => {
        const e = mount({ failSubmits: 1 });
        e.ctl.configure({ enabled: true });
        await advance(700);
        const before = e.submits;
        window.__reboundAutoContinueUnmount();
        await advance(20000);
        return expect({ 'first try refused': [before, 1], 'tries after removal': [e.submits - before, 0] });
      });

      // --- M12 / M14: flood notices ---
      const FLOOD = 'Messages too frequent. Please try again later.';
      await test('M12 "Retry now" does not count the notice still on screen as a second one', async () => {
        const e = mount({ storage: { 'rebound_ac_shield_profile_v1:fake': 'balanced' }, turns: [FLOOD], adapter: () => ({ detectErrorText: () => FLOOD }) });
        e.ctl.configure({ enabled: true });
        await advance(1000);
        e.openDrawer();
        const btn = e.button('Retry now');
        if (btn) btn.click();
        await advance(500);
        return expect({ button: [Boolean(btn), true], on: [e.state().enabled, true], 'safe mode': [e.state().safeMode, false] });
      });
      await test('M14 Safe mode points at the Retry button once the flood pause is over', async () => {
        let clicks = 0;
        const retry = h('button', {}, 'Retry');
        retry.addEventListener('click', () => { clicks += 1; });
        const e = mount({ turns: [FLOOD], adapter: () => ({ detectErrorText: () => FLOOD, findRetryButton: () => retry }) });
        e.body.appendChild(retry);
        e.ctl.configure({ safeMode: true, enabled: true });
        await advance(3600000);
        return expect({ status: [e.state().status, 'safe_pending'], 'names the button': [/Retry/.test(e.state().statusReason), true], 'clicked by itself': [clicks, 0] });
      });

      // --- M13: one approval request per tool call ---
      await test('M13 a tool waiting for approval is announced once and the panel stays closed', async () => {
        const e = mount({ turns: [CALL('write_file')], adapter: toolAdapter, bridge: toolReply, storage: { 'rebound_chat_mode_v1:fake': 'manual' } });
        e.ctl.configure({ enabled: true });
        await advance(1500);
        const opened = !e.drawer().hidden;
        e.button('\u00d7').click();
        await advance(20000);
        const reopened = !e.drawer().hidden;
        const status = e.state().statusReason;
        const lines = e.logLines().filter(t => /MCP approval needed/.test(t)).length;
        const btn = e.button('Approve & Run');
        if (btn) btn.click();
        await advance(8000);
        return expect({ opened: [opened, true], 'opened again by itself': [reopened, false], 'log lines': [lines, 1], status: [/approval needed/.test(status), true], 'still runs once approved': [e.executions().length, 1] });
      });

      // --- M20: a thought that talks about the results tag is not a drift ---
      await test('M20 a thought quoting the results tag does not stop the answer', async () => {
        const kind = t => CAS.detectThoughtDrift(t, { threadArmed: true, connectedProjects: 1, primaryProject: 'demo' }).kind;
        const c = CALL('git_status');
        return expect({
          quoted: [kind(`I will emit one ${c} block and stop. I must never invent <rebound_results> myself, the tool returns it.`), ''],
          'quoted with its end': [kind(`I will emit one ${c} block. The answer comes as <rebound_results> ... </rebound_results> from the tool, so I wait.`), ''],
          invented: [kind(`I call the tool now.\n${c}\n<rebound_results>\n<result index="1" tool="git_status" status="ok">clean</result>\n</rebound_results>\nGood.`), 'hallucinated_results'],
          'invented, still being written': [kind(`I call the tool now, and it says this:\n${c}\n<rebound_results>\n<result index="1" tool="git_status"`), 'hallucinated_results'],
        });
      });

      // --- M21 / start instruction: only in a blank thread, only once ---
      const HANDOFF = 'rebound_chat_handoff_v1:https://fake.test';
      const handoff = () => ({ [HANDOFF]: JSON.stringify({ createdAt: nowMs, prompt: 'RESUME THE WORK', autoSubmit: true }) });
      await test('M21 a handoff is never sent into an existing conversation', async () => {
        const e = mount({ url: 'https://fake.test/c/old', chatAgent: true, turns: [], users: [], adapter: toolAdapter, storage: handoff() });
        await advance(1200);
        e.users = [e.turn('old question')];
        e.turns = [e.turn('Old answer. [REBOUND_DONE]')];
        await advance(20000);
        return expect({ sent: [e.sent.length, 0], on: [e.state().enabled, false], 'kept for the new chat': [HANDOFF in e.local.data, true] });
      });
      await test('M21 a handoff whose send is refused is kept, and said', async () => {
        const e = mount({ url: 'https://fake.test/', chatAgent: true, turns: [], users: [], adapter: toolAdapter, storage: handoff(), failSubmits: 99 });
        await advance(20000);
        return expect({ sent: [e.sent.length, 0], kept: [HANDOFF in e.local.data, true], 'said in the log': [/not sent/i.test(e.logText()), true] });
      });
      await test('M21 normal use: a handoff is sent once in the new chat and Auto follows the thread it creates', async () => {
        const e = mount({ url: 'https://fake.test/', chatAgent: true, turns: [], users: [], adapter: toolAdapter, storage: handoff() });
        await advance(2000);
        const sent = e.sent.slice();
        e.go('https://fake.test/app/new');
        e.users = [e.turn('RESUME THE WORK')];
        await advance(3000);
        return expect({ sent: [sent, ['RESUME THE WORK']], consumed: [HANDOFF in e.local.data, false], on: [e.state().enabled, true] });
      });
      const seed = () => ({ __reboundPendingSeedPayload: { prompt: 'START THE WORK', autoSubmit: true } });
      await test('SEED the start instruction is sent once, not again at each reload', async () => {
        const first = mount({ url: 'https://fake.test/', chatAgent: true, turns: [], users: [], adapter: toolAdapter, window: seed() });
        await advance(8000);
        window.__reboundAutoContinueUnmount();
        const again = mount({ url: 'https://fake.test/c/new', chatAgent: true, adapter: toolAdapter, window: seed(), session: first.session.data });
        await advance(8000);
        window.__reboundAutoContinueUnmount();
        const home = mount({ url: 'https://fake.test/', chatAgent: true, turns: [], users: [], adapter: toolAdapter, window: seed(), session: first.session.data });
        await advance(8000);
        return expect({ 'first load': [first.sent, ['START THE WORK']], 'after a reload': [again.sent.filter(t => t.includes('START')).length, 0], 'after a new chat in the same tab': [home.sent.length, 0] });
      });
      await test('SEED a sign-in page does not use up the start instruction', async () => {
        const login = mount({ url: 'https://fake.test/sign_in', chatAgent: true, turns: [], users: [], adapter: () => ({ supportsToolBridge: true, findComposer: () => null }), window: seed() });
        await advance(20000);
        window.__reboundAutoContinueUnmount();
        const after = mount({ url: 'https://fake.test/', chatAgent: true, turns: [], users: [], adapter: toolAdapter, window: seed(), session: login.session.data });
        await advance(8000);
        return expect({ 'on the sign-in page': [login.sent.length, 0], 'marked as delivered': [Object.keys(login.session.data).some(k => k.startsWith('rebound_seed_delivered_')), false], 'after signing in': [after.sent, ['START THE WORK']] });
      });

      // --- M22: the rest of a continued answer is read ---
      await test('M22 tool calls written after a "Continue" are seen', async () => {
        const el = h('div', { class: 'ds-assistant-message' }, h('p', {}, `${CALL('read_file')}\n<rebound_call>{"project":"demo","tool":"write_file"`));
        const doc = page(h('main', {}, el));
        Object.assign(doc, { createElement: t => new El(t), getElementById: () => ({}) });
        const real = ACS.ADAPTERS.get('deepseek');
        const fake = Object.assign({}, real, { findUserTurns: () => [], findModelTurns: () => [el], isGenerating: () => false });
        const tools = () => P.extractToolCalls(fake.extractTurnText(el)).filter(c => c.valid).map(c => c.tool);
        const savedP = global.ReboundProtocol;
        window.ReboundProtocol = P;
        global.ReboundProtocol = P;
        try {
          CAS.enhanceChatDom(doc, fake, {});
          const p = el.querySelector('p');
          p.textContent = CALL('read_file');
          CAS.enhanceChatDom(doc, fake, {});
          const one = tools();
          p.textContent = `${CALL('read_file')}\n${CALL('write_file')}`;
          CAS.enhanceChatDom(doc, fake, {});
          return expect({ before: [one, ['read_file']], after: [tools(), ['read_file', 'write_file']] });
        } finally { global.ReboundProtocol = savedP; }
      });

      // --- M23: the userscript has no trusted keyboard ---
      await test('M23 userscript: a Lexical field is filled by a paste event, as without a debugger', async () => {
        const events = [];
        const field = h('div', { contenteditable: 'true', role: 'textbox', 'data-lexical-editor': 'true' });
        field.dispatchEvent = ev => { events.push(ev.type); if (ev.type === 'paste') field.textContent = ev.clipboardData.text; return true; };
        const send = h('button', { 'aria-label': 'Send message' }, 'Send');
        const doc = page(h('main', {}, h('form', {}, field, send)));
        Object.assign(doc, { activeElement: field, execCommand: () => false, createElement: t => new El(t), getElementById: () => null, dispatchEvent: () => true });
        send.addEventListener('click', () => { events.push('click'); field.textContent = ''; });
        window.__reboundUserscriptMode = true;
        window.__reboundCdpSend = async m => { events.push(m.type); return { ok: false, reason: 'extension_only' }; };
        setGlobal('InputEvent', global.CustomEvent);
        setGlobal('DataTransfer', class { setData(t, v) { this.text = v; } });
        setGlobal('ClipboardEvent', class { constructor(t, i) { this.type = t; Object.assign(this, i); } });
        const fake = Object.assign({}, ACS.ADAPTERS.get('gemini'), { findComposer: () => field, findSendButton: () => send, isGenerating: () => false, hasComposerAttachment: () => false, findUserTurns: () => [], findModelTurns: () => [] });
        let res = null;
        fake.submitPrompt(doc, 'Hello', { allowNonEmpty: true, allowStaleOnly: true }).then(r => { res = r; }, err => { events.push(String(err)); });
        await advance(10000);
        return expect({ paste: [events.includes('paste'), true], 'refused order tried': [events.includes('CDP_INSERT_TEXT'), false], sent: [Boolean(res && res.ok), true] });
      });


      // --- B2 / B3: one closing message per session ---
      const HIGH = { matched: true, pct: 95, rawText: 'You have used 95% of your limit' };
      const isClosing = t => /^Auto session wrap-up/.test(t);
      await test('B2 a queued message after the closing one does not trigger a second closing', async () => {
        let busy = false;
        const e = mount({ adapter: () => ({ isGenerating: () => busy, detectUsageWarning: () => HIGH }) });
        e.ctl.configure({ enabled: true });
        await advance(8000);
        const first = e.sent.filter(isClosing).length;
        busy = true;
        await advance(2000);
        e.composer.value = 'Also add tests';
        e.key();
        busy = false;
        for (let i = 0; i < 100 && e.sent.length < 2; i += 1) await advance(100);
        e.composer.value = '';
        const queued = e.sent.slice(1).filter(t => t.startsWith('Also add tests')).length;
        e.turns.push(e.turn('Tests are being added, I will continue with the last one next.'));
        await advance(20000);
        return expect({ 'closing sent': [first, 1], 'queued message sent': [queued, 1], 'closings in total': [e.sent.filter(isClosing).length, 1] });
      });
      for (const how of ['key', 'button']) {
        await test(`B3 Safe mode: a closing message sent by hand (${how}) is not prepared again`, async () => {
          const send = h('button', { 'aria-label': 'Send' }, 'Send');
          const e = mount({ adapter: () => ({ detectUsageWarning: () => HIGH, findSendButton: () => send }) });
          e.body.appendChild(send);
          e.ctl.configure({ safeMode: true, enabled: true });
          await advance(8000);
          const draft = e.composer.value;
          if (how === 'key') e.key(); else e.fire('click', { target: send });
          e.composer.value = '';
          e.turns.push(e.turn('State saved, I will continue with the notes next.'));
          await advance(20000);
          return expect({ 'closing prepared': [isClosing(draft), true], 'prepared again': [isClosing(e.composer.value), false], on: [e.state().enabled, false] });
        });
      }

      // --- W: Auto never stops at a limit without its closing message ---
      // The model menu is the one of the Gemini composer (same attributes as the live page on 2027-01-01).
      const gemPage = ACS.getAdapterForHost('gemini.google.com');
      const RESET = '03:28';
      const limitedPage = o => {
        const p = Object.assign({ pct: 40, usable: ['auto'], model: 'neon', limited: false, picks: [], error: '', downgrade: null, busy: false, sticky: false }, o);
        const blocked = () => p.limited && (p.sticky || !p.usable.includes(p.model));
        const NAMES = { auto: 'Auto Adapts to your needs', helium: 'Everyday help Helium', neon: 'Deeper analysis Neon', carbon: 'Code and complex work Carbon' };
        p.adapter = env => ({
          detectUsageWarning: () => ({ matched: true, pct: p.pct, rawText: `${p.pct}%` }),
          detectRateLimit: () => (blocked()
            ? { limited: true, waitSeconds: 12600, resetAtMs: nowMs + 12600000, resetLabel: RESET, rawText: `Limit reached · Resets at ${RESET}` } : null),
          detectModelDowngrade: () => p.downgrade,
          detectErrorText: () => p.error,
          hasPendingUnansweredUserTurn: () => {
            if (p.error || blocked()) return false;
            const mine = env.users[env.users.length - 1];
            return Boolean(mine && (mine.compareDocumentPosition(env.turns[env.turns.length - 1]) & 2));
          },
          isGenerating: () => p.busy,
          submitPrompt: async (d, text) => { env.sent.push(text); env.ask(text); p.busy = !p.slowStart && !(p.limited && !p.usable.includes(p.model)); return { ok: true }; },
          takeFreeModel: gemPage.takeFreeModel,
          putModelBack: gemPage.putModelBack,
        });
        p.open = e => {
          // Real page order here: "is the last message still without an answer" depends on it.
          const placed = text => {
            const m = e.turn(text);
            m.compareDocumentPosition = o => (e.body.childNodes.indexOf(o) < e.body.childNodes.indexOf(m) ? 2 : 4);
            return m;
          };
          e.answer = text => { p.busy = false; e.turns.push(placed(text)); };
          e.ask = text => e.users.push(placed(text));
          const menu = h('div');
          const btn = h('button', { 'data-test-id': 'bard-mode-menu-button' }, 'Model');
          const draw = () => menu.replaceChildren(...Object.keys(NAMES).map(id => {
            const it = h('gem-menu-item', {
              role: 'menuitemradio', 'data-mode-id': id === 'carbon' ? 'upsell_MODE_CATEGORY_ULTRA' : id, 'aria-checked': String(id === p.model),
              'data-test-id': `bard-mode-option-${id === 'carbon' ? 'upsell_MODE_CATEGORY_ULTRA' : id}`,
            }, NAMES[id]);
            it.addEventListener('click', () => { if (p.model !== id) p.picks.push(id); p.model = id; menu.replaceChildren(); });
            return it;
          }));
          btn.addEventListener('click', () => (menu.children.length ? menu.replaceChildren() : draw()));
          e.body.appendChild(btn);
          e.body.appendChild(menu);
          p.menuOpen = () => menu.children.length > 0;
          return e;
        };
        return p;
      };
      const isAnyClosing = t => /^(?:Auto session wrap-up|Cl\u00f4ture auto de session) \(/.test(t);
      const NEXT_REPLY = 'The parser now reads the new files and its tests are green. Remaining work: write the documentation page, then commit.';
      const DONE_REPLY = 'State saved in NEXT_SESSION.md, lessons noted.\n[REBOUND_DONE]';
      // Auto works one normal turn, then `after` happens to the page and the assistant answers.
      const workThen = async (p, after, extra) => {
        const e = p.open(mount(Object.assign({ adapter: p.adapter }, extra)));
        e.ctl.configure({ enabled: true });
        await advance(8000);
        e.worked = e.sent.length === 1 && !isAnyClosing(e.sent[0]);
        after(e);
        await advance(30000);
        e.closings = () => e.sent.filter(isAnyClosing).length;
        return e;
      };

      await test('W1 the quota jumps from 40% to 100% during one answer: the closing goes out, then Auto stops', async () => {
        const p = limitedPage();
        const e = await workThen(p, x => { p.pct = 100; x.answer(NEXT_REPLY); });
        const early = { closings: e.closings(), on: e.state().enabled };
        e.answer('State saved, step 3 comes next.');
        await advance(20000);
        return expect({ worked: [e.worked, true], closings: [early.closings, 1], 'on while closing': [early.on, true], 'messages in total': [e.sent.length, 2], on: [e.state().enabled, false] });
      });
      await test('W2 the limit is reached: the closing goes out on a free model, then the model is put back', async () => {
        const p = limitedPage();
        const e = await workThen(p, x => { p.pct = 100; p.limited = true; x.answer(NEXT_REPLY); });
        const during = { closings: e.closings(), model: p.model };
        e.answer(DONE_REPLY);
        await advance(20000);
        return expect({ worked: [e.worked, true], closings: [during.closings, 1], 'model while closing': [during.model, 'auto'], picks: [p.picks, ['auto', 'neon']], 'messages in total': [e.sent.length, 2], 'menu left open': [p.menuOpen(), false] });
      });
      await test('W2 the first free model is limited too: the next one is taken, never the paid one', async () => {
        const p = limitedPage({ usable: ['helium', 'carbon'] });
        const e = await workThen(p, x => { p.pct = 100; p.limited = true; x.answer(NEXT_REPLY); });
        return expect({ closings: [e.closings(), 1], model: [p.model, 'helium'], paid: [p.picks.includes('carbon'), false] });
      });
      await test('W2 the quota is not readable: the free model gets the closing, never more work', async () => {
        const p = limitedPage();
        const e = await workThen(p, x => { p.limited = true; x.answer(NEXT_REPLY); });
        return expect({ closings: [e.closings(), 1], 'messages in total': [e.sent.length, 2] });
      });
      await test('W2 the user chose another model while the closing was written: their choice stays', async () => {
        const p = limitedPage();
        const e = await workThen(p, x => { p.pct = 100; p.limited = true; x.answer(NEXT_REPLY); });
        p.model = 'helium';
        e.answer(DONE_REPLY);
        await advance(20000);
        return expect({ closings: [e.closings(), 1], model: [p.model, 'helium'], 'menu left open': [p.menuOpen(), false] });
      });
      await test('W3 no free model left: one closing is tried, the model is put back, the work resumes after the reset', async () => {
        const p = limitedPage({ usable: ['carbon'] });
        const e = await workThen(p, x => { p.pct = 100; p.limited = true; x.answer(NEXT_REPLY); });
        await advance(600000);
        const waiting = { sent: e.sent.length, model: p.model, on: e.state().enabled, why: e.state().statusReason.includes(RESET), picks: p.picks.length };
        p.limited = false;
        p.pct = 2;
        await advance(60000);
        return expect({ 'sent at the limit': [waiting.sent, 2], model: [waiting.model, 'neon'], on: [waiting.on, true], 'reset shown': [waiting.why, true], 'models tried once': [waiting.picks, 4], 'sent after the reset': [e.sent.length, 3], closings: [e.closings(), 1] });
      });
      await test('W3 the limit swallowed a work message and no free model is left: the work resumes after the reset', async () => {
        const p = limitedPage({ usable: [] });
        const e = await workThen(p, () => { p.pct = 100; p.limited = true; p.busy = false; });
        await advance(600000);
        const waiting = { sent: e.sent.length, on: e.state().enabled };
        p.limited = false; p.pct = 2;
        for (let i = 0; i < 12 && e.sent.length < 3; i += 1) await advance(10000);
        return expect({ worked: [e.worked, true], 'sent at the limit': [waiting.sent, 2], on: [waiting.on, true], 'sent after the reset': [e.sent.length, 3], closings: [e.closings(), 1] });
      });
      await test('W10 the script carries the version shipped, or open pages keep the old one after an update', () => expect({
        version: [ACS.AUTOCONTINUE_VERSION, JSON.parse(fs.readFileSync(path.join(__dirname, 'extensions/aistudio-bridge/manifest.json'), 'utf8')).version],
        'page script': [/BRIDGE_VERSION = '([^']+)'/.exec(fs.readFileSync(path.join(__dirname, 'extensions/aistudio-bridge/content.js'), 'utf8'))?.[1], ACS.AUTOCONTINUE_VERSION],
        firefox: [JSON.parse(fs.readFileSync(path.join(__dirname, 'extensions/aistudio-bridge/manifest.firefox.json'), 'utf8')).version, ACS.AUTOCONTINUE_VERSION],
      }));
      // Seen live on 2027-01-02: "Limit reached" stays on screen although the model taken answers.
      for (const model of ['neon', 'auto']) {
        await test(`W9 the limit banner never goes away, chat on ${model}: the closing still goes out, once, and its answer is seen`, async () => {
          const p = limitedPage({ sticky: true, model, slowStart: true });
          const e = await workThen(p, x => { p.pct = 100; p.limited = true; x.answer(NEXT_REPLY); });
          const during = { closings: e.closings(), model: p.model };
          p.busy = true;
          await advance(20000);
          e.answer('State saved, step 3 comes next.');
          await advance(30000);
          return expect({ worked: [e.worked, true], closings: [during.closings, 1], 'model while closing': [during.model, 'auto'], 'messages in total': [e.sent.length, 2], 'model at the end': [p.model, model], on: [e.state().enabled, false], 'menu left open': [p.menuOpen(), false] });
        });
      }
      await test('W4 closing switched off by the user: no closing, no other model', async () => {
        const p = limitedPage();
        const e = p.open(mount({ adapter: p.adapter }));
        e.openDrawer();
        const box = e.shadow.find(x => x.tagName === 'LABEL' && /Auto wrap-up/.test(x.textContent)).find(x => x.tagName === 'INPUT');
        box.checked = false;
        (box.listeners.change || []).forEach(f => f({ isTrusted: true, target: box, stopPropagation() {} }));
        e.ctl.configure({ enabled: true });
        await advance(8000);
        p.pct = 100; p.limited = true;
        e.answer(NEXT_REPLY);
        await advance(30000);
        return expect({ closings: [e.sent.filter(isAnyClosing).length, 0], picks: [p.picks, []] });
      });
      await test('W5 the assistant repeats itself: one closing, then Auto stops', async () => {
        const p = limitedPage();
        const same = 'I will continue with step 2 next, the same way as before, one file after the other.';
        const e = p.open(mount({ adapter: p.adapter, turns: [same] }));
        e.ctl.configure({ enabled: true });
        for (let i = 0; i < 6 && !e.sent.some(isAnyClosing) && e.state().enabled; i += 1) { await advance(10000); if (!e.sent.some(isAnyClosing)) e.answer(same); }
        const closings = e.sent.filter(isAnyClosing).length;
        e.answer(same);
        await advance(20000);
        return expect({ closings: [closings, 1], 'closings in total': [e.sent.filter(isAnyClosing).length, 1], on: [e.state().enabled, false] });
      });
      await test('W6 the limit falls on the closing itself, left without an answer: it goes out again on a free model', async () => {
        const p = limitedPage();
        const e = await workThen(p, x => { p.pct = 93; x.answer(NEXT_REPLY); });
        const first = e.closings();
        p.pct = 100; p.limited = true; p.busy = false;
        await advance(30000);
        const again = { closings: e.closings(), model: p.model };
        e.answer(DONE_REPLY);
        await advance(20000);
        return expect({ first: [first, 1], 'after the limit': [again.closings, 2], model: [again.model, 'auto'], 'closings in total': [e.closings(), 2], 'model at the end': [p.model, 'neon'] });
      });
      await test('W6 the closing is left without an answer and no free model is left: one more try, then the work resumes after the reset', async () => {
        const p = limitedPage({ usable: [] });
        const e = await workThen(p, x => { p.pct = 93; x.answer(NEXT_REPLY); });
        p.pct = 100; p.limited = true; p.busy = false;
        await advance(600000);
        const waiting = { closings: e.closings(), on: e.state().enabled, why: e.state().statusReason.includes(RESET) };
        p.limited = false; p.pct = 2;
        for (let i = 0; i < 60 && e.sent.length < 4; i += 1) await advance(10000);
        return expect({ 'closings at the limit': [waiting.closings, 2], on: [waiting.on, true], 'reset shown': [waiting.why, true], 'closings in total': [e.closings(), 2], 'messages in total': [e.sent.length, 4] });
      });
      await test('W6 the closing was answered and the limit falls after it: Auto stops, nothing more is sent', async () => {
        const p = limitedPage();
        const e = await workThen(p, x => { p.pct = 93; x.answer(NEXT_REPLY); });
        p.pct = 100; p.limited = true;
        e.answer('State saved, step 3 comes next.');
        await advance(30000);
        return expect({ closings: [e.closings(), 1], picks: [p.picks, []], on: [e.state().enabled, false] });
      });
      await test('W7 Safe mode: the model is never changed for the user', async () => {
        const p = limitedPage({ pct: 100, limited: true });
        const e = p.open(mount({ adapter: p.adapter }));
        e.ctl.configure({ safeMode: true, enabled: true });
        await advance(30000);
        return expect({ picks: [p.picks, []], sent: [e.sent.length, 0] });
      });
      await test('W8 the last allowed turn is the closing, even when a Continue button is shown', async () => {
        const p = limitedPage({ pct: 5 });
        const PARTS = ['Parser rewritten and its tests are green.', 'Documentation page drafted with two examples.', 'Release notes written, screenshots attached.', 'State saved for next time.'];
        let clicks = 0;
        const more = h('button', {}, 'Continue');
        more.addEventListener('click', () => { clicks += 1; p.busy = true; });
        const e = p.open(mount({ adapter: env => Object.assign(p.adapter(env), { findContinueButton: () => more }) }));
        e.ctl.configure({ maxTurns: 3, enabled: true });
        for (let i = 0; i < 4; i += 1) { await advance(10000); e.answer(PARTS[i]); }
        await advance(20000);
        return expect({ clicks: [clicks, 2], closings: [e.sent.filter(isAnyClosing).length, 1], sent: [e.sent.length, 1] });
      });
      await test('W9 the site moves to a lower model: the closing goes out before Auto stops', async () => {
        const p = limitedPage();
        const e = await workThen(p, x => { p.downgrade = { downgraded: true, detail: 'x', reason: 'model_downgraded (x)' }; x.answer(NEXT_REPLY); });
        const closings = e.closings();
        e.answer('State saved, step 3 comes next.');
        await advance(20000);
        return expect({ closings: [closings, 1], 'messages in total': [e.sent.length, 2], on: [e.state().enabled, false] });
      });
      await test('W11 every work message asks to note the state and the lessons before saying it is done', async () => {
        const texts = ['Step 1 done, I will continue with step 2 next.', '\u00c9tape 1 termin\u00e9e, je continue avec la suite.']
          .map(lastTurnText => ACS.buildContinuationPrompt({ lastTurnText }, { maxConsecutive: 8, promptPreset: 'dev' }, 1));
        const known = texts.map(x => ACS.isStaleAutoContinueText(x, 'other', '', []));
        return expect({ en: [/finished \(state and lessons noted\)/.test(texts[0]), true], fr: [/une fois fini \(\u00e9tat et le\u00e7ons not\u00e9s\)/.test(texts[1]), true], 'known as ours': [known, [true, true]] });
      });
      await test('W10 the site answers the closing with an error: the closing goes out again, then Auto stops', async () => {
        const p = limitedPage();
        const e = await workThen(p, x => { p.pct = 95; x.answer(NEXT_REPLY); });
        const first = e.closings();
        p.error = 'Something went wrong. Please try again.';
        e.answer('Something went wrong.');
        await advance(60000);
        const second = e.closings();
        p.error = '';
        e.answer('State saved, step 3 comes next.');
        await advance(20000);
        return expect({ first: [first, 1], 'after the error': [second > 1, true], 'only closings': [e.sent.length - e.closings(), 1], on: [e.state().enabled, false] });
      });

      // --- B4: the panel is redrawn after a checkbox is ticked ---
      await test('B4 the panel is redrawn after a checkbox click, not while text is typed', async () => {
        const e = mount({});
        e.openDrawer();
        const inDrawer = pred => e.drawer().find(pred);
        const box = inDrawer(x => x.tagName === 'INPUT' && x.type === 'checkbox');
        e.shadow.activeElement = box;
        box.checked = true;
        (box.listeners.change || []).forEach(f => f());
        const after = { on: e.state().enabled, stop: Boolean(inDrawer(x => x.textContent === 'STOP')) };
        const field = inDrawer(x => x.tagName === 'TEXTAREA' || (x.tagName === 'INPUT' && x.type !== 'checkbox'));
        e.shadow.activeElement = field;
        await advance(3000);
        return expect({ on: [after.on, true], 'STOP shown': [after.stop, true], 'a text field exists': [Boolean(field), true], 'typed field left alone': [Boolean(field) && e.drawer().contains(field), true] });
      });

      // --- B5: /pack is a command ---
      for (const how of ['key', 'button']) {
        await test(`B5 /pack is handled by the panel, not sent as a message (${how})`, async () => {
          const send = h('button', { 'aria-label': 'Send' }, 'Send');
          const e = mount({ chatAgent: true, adapter: () => ({ supportsToolBridge: true, findSendButton: () => send }) });
          e.body.appendChild(send);
          await advance(300);
          e.composer.value = '/pack fix the bug';
          const ev = how === 'key' ? e.key() : e.fire('click', { target: send });
          await advance(3000);
          return expect({ intercepted: [ev.prevented, true], sent: [e.sent.length, 0] });
        });
      }
    } finally {
      Date.now = realNow;
      Object.assign(ACS.DEFAULT_CONFIG, savedConfig);
      ACS.ADAPTERS.delete('fake');
      for (const [k, desc] of savedGlobals) { if (desc) Object.defineProperty(global, k, desc); else delete global[k]; }
      if (global.setTimeout !== realSetTimeout) global.setTimeout = realSetTimeout;
    }
  }
  await autocontinueSafetyTests();

  console.log(results.join('\n'));
  process.exit(results.some(r => r.startsWith('FAIL')) ? 1 : 0);
})().catch(err => {
  console.log(results.join('\n'));
  console.error('ERROR:', err);
  process.exit(2);
});

// Runs the real content.js / background.js in a fake page or fake chrome on a virtual clock, and checks that an
// action never runs twice, in another conversation or in another project, and that a user draft is never touched.
async function contentSafetyTests() {
  const vm = require('vm');
  const src = name => fs.readFileSync(path.join(EXT_DIR, name), 'utf8');
  const CALL = '<rebound_call>{"tool":"write_file","arguments":{"path":"a.txt","content":"x"}}</rebound_call>';
  const CONV = 'https://aistudio.google.com/prompts/';

  const check = async (name, fn) => {
    try {
      const bad = await fn();
      ok(name, !bad, typeof bad === 'string' ? bad : JSON.stringify(bad));
    } catch (err) {
      ok(name, false, String((err && err.stack) || err).split('\n').slice(0, 3).join(' | '));
    }
  };

  function makeClock() {
    let now = 1.8e12;
    let seq = 0;
    let queue = [];
    const flush = async () => { for (let i = 0; i < 4; i++) await new Promise(r => setImmediate(r)); };
    const add = (f, ms, every) => { queue.push({ id: ++seq, at: now + Math.max(0, ms || 0), f, every }); return seq; };
    const clear = id => { queue = queue.filter(t => t.id !== id); };
    return {
      count: () => queue.length,
      globals: {
        setTimeout: (f, ms) => add(f, ms, 0),
        setInterval: (f, ms) => add(f, ms, Math.max(1, ms || 1)),
        clearTimeout: clear,
        clearInterval: clear,
        Date: class extends Date {
          constructor(...a) { if (a.length) super(...a); else super(now); }
          static now() { return now; }
        },
      },
      async run(ms) {
        const end = now + ms;
        for (;;) {
          await flush();
          queue.sort((a, b) => a.at - b.at || a.id - b.id);
          if (!queue.length || queue[0].at > end) break;
          const t = queue.shift();
          now = Math.max(now, t.at);
          if (t.every) queue.push(Object.assign(t, { at: now + t.every }));
          t.f();
        }
        now = end;
      },
    };
  }

  function mkEl(tag, props) {
    const listeners = {};
    const attrs = {};
    let text = '';
    const el = {
      tagName: String(tag).toUpperCase(), children: [], dataset: {}, style: {}, listeners, value: '', className: '',
      isConnected: true, nodeType: 1, hidden: false, isContentEditable: false,
      classList: { add() {}, remove() {}, toggle() {}, contains: c => String(el.className).split(' ').includes(c) },
      setAttribute(k, v) { attrs[k] = String(v); },
      getAttribute: k => (k in attrs ? attrs[k] : null),
      addEventListener(t, f) { (listeners[t] || (listeners[t] = [])).push(f); },
      removeEventListener(t, f) { listeners[t] = (listeners[t] || []).filter(x => x !== f); },
      append(...n) { el.children.push(...n); },
      appendChild(n) { el.children.push(n); n.isConnected = true; return n; },
      replaceChildren(...n) { el.children = n; },
      remove() { el.isConnected = false; },
      attachShadow() { const s = mkEl('shadow'); s.adoptedStyleSheets = []; el.shadow = s; return s; },
      querySelector: () => null,
      querySelectorAll: () => [],
      closest: () => null,
      contains: n => n === el,
      getClientRects: () => [1],
      getBoundingClientRect: () => ({ width: 300, height: 40, top: 600, bottom: 640, left: 0, right: 300 }),
      setSelectionRange() {},
      add(n) { el.children.push(n); },
      scrollIntoView() {},
      focus() {},
      click() { el.dispatchEvent({ type: 'click', target: el, stopPropagation() {}, preventDefault() {} }); },
      dispatchEvent(e) { (listeners[e.type] || []).slice().forEach(f => f(e)); return true; },
      cloneNode() { const c = mkEl(tag); c.textContent = el.textContent; return c; },
      get textContent() { return text || el.children.map(c => (c && c.textContent) || '').join(''); },
      set textContent(v) { text = String(v); },
      get childElementCount() { return el.children.length; },
    };
    return Object.assign(el, props || {});
  }

  // Every button drawn in the Rebound panel, by its text.
  const allEls = el => [el, ...(el.children || []).flatMap(c => (c && c.tagName ? allEls(c) : []))];

  function bootPage(opts) {
    const o = opts || {};
    const clock = makeClock();
    // users: user turns; turns: model turns; generating: the page shows its Stop button.
    const page = { users: [], turns: o.turns || [], generating: false, sent: [], rpc: [], errors: [], observers: [], intervals: 0 };
    const composer = mkEl('textarea');
    const runBtn = mkEl('button', { className: 'run-button' });
    const stopBtn = mkEl('button', { className: 'stoppable' });
    runBtn.click = () => {
      if (!composer.value) return;
      page.sent.push(composer.value);
      composer.value = '';
      if (page.onSend) page.onSend();
    };
    runBtn.closest = sel => (sel.includes('ms-run-button') && !sel.includes('header') ? runBtn : null);
    const doc = mkEl('document', { readyState: 'complete', title: '', documentElement: mkEl('html'), body: mkEl('body') });
    doc.createElement = tag => mkEl(tag, { isConnected: false });
    doc.createTextNode = t => ({ textContent: t });
    doc.getElementById = () => null;
    doc.querySelectorAll = sel => {
      const extra = page.query && page.query(sel);
      if (extra) return extra;
      if (sel.startsWith('ms-chat-turn[data-turn-role="Model"]')) return page.turns;
      if (sel === 'ms-prompt-input-wrapper textarea') return [composer];
      if (sel === 'ms-run-button button') return page.generating ? [] : [runBtn];
      if (sel === 'ms-run-button button.stoppable') return page.generating ? [stopBtn] : [];
      return [];
    };
    doc.querySelector = sel => {
      if (sel.startsWith('ms-chat-turn,')) return page.users[0] || page.turns[0] || null;
      return doc.querySelectorAll(sel)[0] || null;
    };
    const store = () => {
      const m = {};
      return { getItem: k => (k in m ? m[k] : null), setItem: (k, v) => { m[k] = String(v); }, removeItem: k => { delete m[k]; } };
    };
    page.state = {
      projects: [{ id: 'p', name: 'P', enabled: true, connected: true, toolCount: 1 }],
      settings: Object.assign({ mode: 'full_auto', turnDelayMs: 0, autoInject: false }, o.settings),
      transport: o.transport || 'ext',
    };
    const answer = async msg => {
      page.rpc.push(msg);
      if (msg.type === 'EXECUTE_CALLS') {
        return o.exec ? o.exec(msg) : { ok: true, results: msg.calls.map(c => ({ ok: true, tool: c.tool, text: 'RESULT' })) };
      }
      if (msg.type === 'SLEEP_MS') return { ok: true };
      return { ok: true, state: page.state };
    };
    const chrome = {
      runtime: {
        lastError: null,
        get id() { return page.chromeError || o.noRuntimeId ? undefined : 'ext'; }, // Chrome clears it for the old copy
        getURL: x => x,
        sendMessage(msg, cb) { if (page.chromeError) throw new Error(page.chromeError); answer(msg).then(cb); },
      },
    };
    const ctx = Object.assign({
      console: { log() {}, warn() {}, error: (...a) => page.errors.push(a.map(x => (x && x.stack) || String(x)).join(' ')) },
      URL, document: doc, location: { href: o.url || `${CONV}AAA` }, sessionStorage: store(), localStorage: store(), chrome,
      navigator: { platform: 'Win32', userAgent: 'x', clipboard: { writeText: async t => { page.clipboard = t; } } },
      MutationObserver: class { constructor(f) { this.f = f; } observe() { page.observers.push(this); } disconnect() { page.observers = page.observers.filter(x => x !== this); } },
      getComputedStyle: () => ({ display: 'block', visibility: 'visible', opacity: '1' }),
      Event: class { constructor(t, i) { this.type = t; Object.assign(this, i); } },
      HTMLTextAreaElement: function () {}, HTMLInputElement: function () {},
      Option: function (t, v) { return mkEl('option', { value: v }); },
      innerWidth: 1280, innerHeight: 720, listeners: {},
      requestAnimationFrame: f => clock.globals.setTimeout(f, 16),
    }, clock.globals, o.globals);
    ctx.addEventListener = (t, f) => { (ctx.listeners[t] || (ctx.listeners[t] = [])).push(f); };
    ctx.removeEventListener = (t, f) => { ctx.listeners[t] = (ctx.listeners[t] || []).filter(x => x !== f); };
    ctx.InputEvent = ctx.KeyboardEvent = ctx.CustomEvent = ctx.MouseEvent = ctx.PointerEvent = ctx.Event;
    ctx.window = ctx.self = ctx.globalThis = ctx;
    if (o.userscript) {
      ctx.__reboundUserscriptMode = true;
      ctx.__reboundCdpSend = answer;
    }
    vm.createContext(ctx);
    vm.runInContext(src('protocol.js'), ctx);
    if (o.realPower) vm.runInContext(src('power.js'), ctx);
    else if (o.power) ctx.ReboundAiStudioPower = o.power;
    vm.runInContext(src('content.js'), ctx);
    const h = {
      ctx, doc, page, composer, runBtn, stopBtn, clock,
      run: ms => clock.run(ms),
      turn: (text, props) => { const t = mkEl('ms-chat-turn', props); t.textContent = text; return t; },
      // One page change, as the browser reports it.
      mutate: async () => { page.observers.forEach(x => x.f([{ target: doc.body }])); await clock.run(1); },
      executed: () => page.rpc.filter(m => m.type === 'EXECUTE_CALLS'),
      key: ev => (doc.listeners.keydown || []).slice().forEach(f => f(Object.assign({ isTrusted: true, target: composer }, ev))),
      click: target => (doc.listeners.click || []).slice().forEach(f => f({ isTrusted: true, target })),
      host: () => [doc, doc.body, doc.documentElement].flatMap(e => e.children).find(c => c.id === 'rebound-aistudio-host'),
      // The answer is written under our eyes: Stop button first, then the text, then the Run button again.
      generate: async (text, props) => {
        page.generating = true;
        await h.mutate();
        await clock.run(400);
        const t = h.turn(text.slice(0, 12), props);
        page.turns = [...page.turns, t];
        await h.mutate();
        await clock.run(400);
        t.textContent = text;
        await h.mutate();
        await clock.run(200);
        page.generating = false;
        await h.mutate();
        return t;
      },
    };
    return h;
  }

  await check('H1 content.js runs from load to its first GET_STATE without error, and keeps running', async () => {
    const h = bootPage({ realPower: true });
    await h.run(2000);
    const states = h.page.rpc.filter(m => m.type === 'GET_STATE').length;
    if (h.page.errors.length || !states || !h.page.observers.length || !h.ctx.__reboundAutoContinueControl) {
      return { errors: h.page.errors, states, observers: h.page.observers.length };
    }
  });
  const hold = () => { const g = {}; g.wait = new Promise(r => { g.release = r; }); return g; };
  const RESULTS = { ok: true, results: [{ ok: true, tool: 'write_file', text: 'RESULT' }] };
  const buttons = h => allEls(h.host().shadow).filter(e => e.tagName === 'BUTTON');
  const button = (h, text) => buttons(h).find(b => b.textContent === text);
  const pillOf = h => allEls(h.host().shadow).find(e => e.className === 'pill');

  await check('normal use: a call written under our eyes runs once and its result is sent once (saved chat, new chat saved on the way, fast answer)', async () => {
    const out = [];
    for (const mode of ['saved', 'new', 'new_saved_while_running', 'fast', 'after_history']) {
      const isNew = mode.startsWith('new');
      const gate = hold();
      const h = bootPage({ url: CONV + (isNew ? 'new_chat' : 'AAA'), exec: async () => { await gate.wait; return RESULTS; } });
      await h.run(500);
      if (mode === 'after_history') {
        h.page.users = [h.turn('old question')];
        h.page.turns = [h.turn(CALL)];
        await h.mutate();
        await h.run(3000);
      }
      if (!h.page.users.length) h.page.users = [h.turn('please write a.txt')];
      if (mode === 'new') {
        h.page.generating = true;
        await h.mutate();
        await h.run(300);
        h.ctx.location.href = `${CONV}NEW1`;
      }
      if (mode === 'fast') {
        h.page.generating = true;
        await h.mutate();
        await h.run(300);
        h.page.turns = [h.turn(CALL)];
        h.page.generating = false;
        await h.mutate();
      } else {
        await h.generate(CALL);
      }
      await h.run(1000);
      if (mode === 'new_saved_while_running') h.ctx.location.href = `${CONV}NEW1`;
      await h.run(500);
      gate.release();
      await h.run(8000);
      const sent = h.page.sent.filter(s => s.includes('RESULT')).length;
      if (h.executed().length !== 1 || sent !== 1 || h.page.sent.length !== 1) out.push({ mode, executed: h.executed().length, sent: h.page.sent });
    }
    if (out.length) return out;
  });

  await check('H5 results of a tool started in one conversation are never sent in another one', async () => {
    const out = [];
    for (const from of ['AAA', 'new_chat']) {
      const gate = hold();
      const h = bootPage({ url: CONV + from, exec: async () => { await gate.wait; return RESULTS; } });
      await h.run(500);
      h.page.users = [h.turn('question A')];
      await h.generate(CALL);
      await h.run(1000);
      const started = h.executed().length;
      h.ctx.location.href = `${CONV}BBB`;
      h.page.users = [h.turn('question B')];
      h.page.turns = [h.turn('another conversation')];
      gate.release();
      await h.run(6000);
      if (started !== 1 || h.page.sent.length || h.composer.value) out.push({ from, started, sent: h.page.sent, composer: h.composer.value });
    }
    if (out.length) return out;
  });

  await check('H5 an old conversation opened from a new chat is not taken for that chat being saved: its last call does not run', async () => {
    const out = [];
    for (const busy of [false, true]) {
      const h = bootPage({ url: `${CONV}new_chat` });
      await h.run(500);
      if (busy) {
        h.page.users = [h.turn('question A')];
        await h.generate('A plain answer.');
        await h.run(2000);
      }
      h.ctx.location.href = `${CONV}OLD`;
      await h.mutate();
      await h.run(300); // the page changes its address before it draws the other conversation
      h.page.users = [h.turn('old question')];
      h.page.turns = [h.turn(CALL)];
      await h.mutate();
      await h.run(6000);
      if (h.executed().length || h.page.sent.length) out.push({ busy, executed: h.executed().length, sent: h.page.sent });
    }
    if (out.length) return out;
  });

  await check('H7 a draft in the chat box is neither replaced nor sent; the results leave once it is gone', async () => {
    const h = bootPage();
    await h.run(500);
    h.composer.value = 'MY DRAFT';
    await h.generate(CALL);
    await h.run(6000);
    const held = { sent: h.page.sent.slice(), draft: h.composer.value };
    h.composer.value = '';
    await h.run(6000);
    if (held.sent.length || held.draft !== 'MY DRAFT' || h.page.sent.length !== 1 || !h.page.sent[0].includes('RESULT') || h.executed().length !== 1) {
      return { held, sent: h.page.sent, executed: h.executed().length };
    }
  });

  await check('H7 text typed while Rebound waits for the Run button is not sent with the results', async () => {
    const h = bootPage();
    await h.run(500);
    h.runBtn.disabled = true;
    await h.generate(CALL);
    await h.run(700);
    const written = h.composer.value.includes('RESULT');
    h.composer.value += ' MY WORDS';
    h.runBtn.disabled = false;
    await h.run(4000);
    if (!written || h.page.sent.length || !h.composer.value.includes('MY WORDS')) return { written, sent: h.page.sent, composer: h.composer.value };
  });

  await check('H8 a call that was already in the conversation does not run again when its history loads late (text and native calls)', async () => {
    const out = [];
    const native = [{ tool: 'write_file', project: '', valid: true, native: true, arguments: { path: 'a.txt' } }];
    for (const mode of ['late', 'late_twice', 'native_late', 'native_on_time']) {
      const isNative = mode.startsWith('native');
      const old = isNative ? { native } : {};
      const seed = mkEl('ms-chat-turn', old);
      seed.textContent = 'write_file {"path":"a.txt"}';
      const h = bootPage({
        turns: mode === 'native_on_time' ? [seed] : [],
        power: { findNativeFunctionCallWidgets: t => t.native || [] },
      });
      await h.run(500);
      if (mode === 'late_twice') {
        h.page.turns = [h.turn('')];
        await h.mutate();
        await h.run(2000);
      }
      if (mode !== 'native_on_time') h.page.turns = [isNative ? seed : h.turn(CALL)];
      await h.mutate();
      await h.run(8000);
      if (h.executed().length || h.page.sent.length) out.push({ mode, executed: h.executed().length });
    }
    if (out.length) return out;
  });

  await check('H9 after STOP, a line break or a key typed elsewhere does not restart the stopped call, and a real message resumes with new calls only', async () => {
    const h = bootPage();
    await h.run(500);
    h.page.generating = true;
    await h.mutate();
    await h.run(300);
    h.page.turns = [h.turn(CALL)];
    h.click(h.stopBtn);
    h.page.generating = false;
    await h.mutate();
    await h.run(1000);
    const seen = [];
    h.key({ key: 'Enter', shiftKey: true });
    await h.mutate();
    await h.run(2500);
    seen.push(h.executed().length);
    h.key({ key: 'Enter', isComposing: true });
    h.key({ key: 'Enter', target: mkEl('input') });
    await h.mutate();
    await h.run(2500);
    seen.push(h.executed().length);
    h.key({ key: 'Enter' });
    await h.mutate();
    await h.run(2500);
    seen.push(h.executed().length);
    await h.generate(CALL.replace('a.txt', 'b.txt'));
    await h.run(3000);
    seen.push(h.executed().length);
    if (seen.join() !== '0,0,0,1' || h.executed()[0].calls[0].arguments.path !== 'b.txt') return seen;
  });

  await check('H11 in the page, a call followed by an explanation waits for approval instead of running', async () => {
    const h = bootPage();
    await h.run(500);
    await h.generate(`Never run this:\n${CALL.replace('write_file', 'delete_path')}\nThat would delete everything, do not do it.`);
    await h.run(3000);
    const auto = h.executed().length;
    const bRun = button(h, 'Run & reply');
    if (bRun) bRun.click();
    await h.run(3000);
    if (auto || !bRun || h.executed().length !== 1 || h.executed()[0].userApproved !== true) return { auto, card: Boolean(bRun), after: h.executed().length };
  });

  await check('M5 EXECUTE_CALLS names its conversation: other conversation = other id, reload = same id, new chat keeps its id once saved', async () => {
    const idFor = async (url, saveAs) => {
      const h = bootPage({ url });
      await h.run(500);
      h.page.users = [h.turn('question')];
      await h.generate(CALL);
      await h.run(2000);
      if (saveAs) {
        h.ctx.location.href = saveAs;
        await h.generate(CALL.replace('a.txt', 'b.txt'));
        await h.run(2000);
      }
      return h.executed().map(m => m.conversationId);
    };
    const a = await idFor(`${CONV}AAA?model=x`);
    const a2 = await idFor(`${CONV}AAA`);
    const b = await idFor(`${CONV}BBB`);
    const n = await idFor(`${CONV}new_chat`, `${CONV}NEW1`);
    const n2 = await idFor(`${CONV}new_chat`);
    if (a[0] !== '/prompts/AAA' || a2[0] !== a[0] || b[0] !== '/prompts/BBB' || !n[0] || n[0] === n2[0] || /new_chat/.test(n[0]) || n.length !== 2 || n[0] !== n[1]) {
      return { a, a2, b, n, n2 };
    }
  });

  await check('M5 "New chat" clicked on an unsaved chat (same address) starts another conversation', async () => {
    const gate = hold();
    let calls = 0;
    const h = bootPage({ url: `${CONV}new_chat`, exec: async () => { calls += 1; if (calls === 1) await gate.wait; return RESULTS; } });
    await h.run(500);
    h.page.users = [h.turn('question one')];
    await h.generate(CALL);
    await h.run(1000);
    h.page.users = [];
    h.page.turns = [];
    await h.mutate();
    gate.release();
    await h.run(4000);
    const leaked = h.page.sent.slice();
    h.page.users = [h.turn('question two')];
    await h.generate(CALL);
    await h.run(3000);
    const ids = h.executed().map(m => m.conversationId);
    if (leaked.length || ids.length !== 2 || ids[0] === ids[1]) return { leaked, ids };
  });

  await check('M15 results are not counted as sent while an answer is being written: they leave when it ends', async () => {
    const gate = hold();
    const h = bootPage({ exec: async () => { await gate.wait; return RESULTS; } });
    await h.run(500);
    await h.generate(CALL);
    await h.run(1000);
    h.page.generating = true; // the user sent another message meanwhile
    await h.mutate();
    gate.release();
    await h.run(3000);
    const during = { sent: h.page.sent.length, composer: h.composer.value };
    h.page.turns = [...h.page.turns, h.turn('Noted.')];
    h.page.generating = false;
    await h.mutate();
    await h.run(4000);
    if (during.sent || during.composer || h.page.sent.length !== 1 || !h.page.sent[0].includes('RESULT') || h.executed().length !== 1) {
      return { during, sent: h.page.sent };
    }
  });

  await check('M15 results held back leave with the next tool results when the next answer calls a tool', async () => {
    let n = 0;
    const h = bootPage({ exec: async () => { n += 1; return { ok: true, results: [{ ok: true, tool: 'write_file', text: `RESULT${n}` }] }; } });
    await h.run(500);
    h.composer.value = 'MY DRAFT';
    await h.generate(CALL);
    await h.run(2000);
    h.composer.value = ''; // sent by the user
    await h.generate(CALL.replace('a.txt', 'b.txt'));
    await h.run(5000);
    if (h.page.sent.length !== 1 || !/RESULT1[\s\S]*RESULT2/.test(h.page.sent[0]) || h.executed().length !== 2) return { sent: h.page.sent, executed: h.executed().length };
  });

  await check('M16 the pill STOP cancels a message being prepared (Run button or attachment wait) and shows the pause', async () => {
    const out = [];
    for (const mode of ['run_button', 'attachment']) {
      const h = bootPage({
        exec: async () => Object.assign({}, RESULTS, mode === 'attachment' ? { images: [{ mimeType: 'image/png', data: 'QUJD' }] } : {}),
        globals: {
          atob, Uint8Array,
          File: function (parts, name, i) { this.name = name; this.type = i.type; },
          DataTransfer: function () { this.items = { add() {} }; },
          ClipboardEvent: function (t) { this.type = t; },
        },
      });
      await h.run(500);
      h.composer.addEventListener('paste', () => h.page.observers.forEach(x => x.f([{ target: h.composer, addedNodes: [mkEl('img')] }])));
      h.runBtn.disabled = true;
      await h.generate(CALL);
      await h.run(700);
      const stop = button(h, 'STOP');
      if (stop) stop.click();
      const label = pillOf(h).textContent;
      h.runBtn.disabled = false;
      await h.run(6000);
      if (!stop || h.page.sent.length || h.composer.value || !/PAUSE/.test(label)) out.push({ mode, stop: Boolean(stop), sent: h.page.sent, composer: h.composer.value, label });
    }
    if (out.length) return out;
  });

  await check('M17 the mode chosen for this tab goes with the calls; without a tab choice the global mode decides', async () => {
    const h = bootPage({ settings: { mode: 'manual' } });
    await h.run(500);
    h.ctx.__reboundAutoContinueControl.configure({ enabled: true });
    await h.generate(CALL);
    await h.run(2000);
    const h2 = bootPage();
    await h2.run(500);
    await h2.generate(CALL);
    await h2.run(2000);
    const got = [h.executed()[0], h2.executed()[0]].map(m => (m ? m.modeOverride || 'none' : 'not run'));
    if (got.join() !== 'full_auto,none') return got;
  });

  await check('M18 automatic instruction injection opens the panel 6 times at most when the project changes', async () => {
    const h = bootPage({ settings: { autoInject: true } });
    const panelText = mkEl('textarea');
    const toggle = mkEl('button');
    let opened = 0;
    let open = true;
    toggle.click = () => { opened += 1; };
    h.page.query = sel => {
      if (sel === 'ms-system-instructions textarea') return open ? [panelText] : [];
      if (sel === 'button[aria-label*="System instructions" i]') return [toggle];
      return null;
    };
    await h.run(5000);
    const injected = panelText.value.includes('REBOUND_MCP_START');
    open = false;
    h.page.state = Object.assign({}, h.page.state, { projects: [{ id: 'q', name: 'Q', enabled: true, connected: true, toolCount: 1 }] });
    (h.ctx.listeners.focus || []).forEach(f => f());
    await h.run(90000);
    if (!injected || opened < 1 || opened > 6) return { injected, opened };
  });

  await check('B6 the automatic resume after MAX_TOKENS counts as a turn and stops at the turn limit', async () => {
    let telemetry = null;
    const h = bootPage({ settings: { maxConsecutiveTurns: 2 }, power: { installPassiveNetworkTelemetry: f => { telemetry = f; } } });
    await h.run(500);
    for (let i = 0; i < 5; i++) {
      telemetry({ finishReason: 'MAX_TOKENS' });
      await h.generate(`${i} ${'long answer '.repeat(30)}`);
      await h.run(4000);
    }
    if (h.page.sent.length !== 2) return { sent: h.page.sent.length };
  });

  await check('B7 when the extension is reloaded, the old copy leaves nothing behind (timers, observer, listeners, pill)', async () => {
    const bad = [];
    for (const how of ['quiet page', 'a message fails']) {
      const h = bootPage({ noRuntimeId: how !== 'quiet page' });
      await h.run(5000); // the page state is asked again at most every 4 s
      const host = h.host();
      h.page.chromeError = 'Extension context invalidated.';
      if (how !== 'quiet page') (h.ctx.listeners.focus || []).forEach(f => f({}));
      await h.run(40000);
      const left = {
        how,
        timers: h.clock.count(),
        observers: h.page.observers.length,
        listeners: ['keydown', 'click', 'pointerdown', 'visibilitychange'].filter(t => (h.doc.listeners[t] || []).length),
        pill: host.isConnected,
      };
      if (left.timers || left.observers || left.listeners.length || left.pill) bad.push(left);
    }
    if (bad.length) return bad;
  });

  await check('userscript mode hides the buttons its server refuses, and only there', async () => {
    const labels = async opts => {
      const h = bootPage(Object.assign({ realPower: true }, opts));
      await h.run(500);
      pillOf(h).click();
      await h.run(100);
      return buttons(h).map(b => b.title || b.textContent);
    };
    const refused = ['Launch Swarm', 'Open AI Studio Compare mode tab', 'Remove', '+ Connect project(s)'];
    const shown = async opts => { const l = await labels(opts); return refused.filter(x => l.includes(x)); };
    const cdp = await shown({ transport: 'cdp' });
    const ext = await shown({ transport: 'ext' });
    const us = [...await shown({ transport: 'cdp', userscript: true }), ...await shown({ transport: 'ext', userscript: true })];
    if (us.length || cdp.length !== 2 || ext.length !== 2) return { us, cdp, ext };
  });
  // ---- protocol.js ----
  const wrapCall = o => '<rebound_call>\n```json\n' + JSON.stringify(o) + '\n```\n</rebound_call>';
  const writeCall = content => ({ tool: 'write_file', arguments: { path: 'd.md', content } });

  await check('H10/M4 a call body reaches the tool untouched when it contains Rebound tags or markers', async () => {
    const bodies = [
      'A <rebound_results>\nkeep me\n</rebound_results> B',
      `A ${P.MARKER_START} keep ${P.MARKER_END} B`,
      'end with </rebound_call>',
      'show <rebound_call>{"tool":"x"}</rebound_call> and </rebound_call> again',
      'open only <rebound_call> and <rebound_results>',
    ];
    const bad = bodies.filter(b => {
      const c = P.extractToolCalls(`Text.\n${wrapCall(writeCall(b))}\n${wrapCall({ tool: 'git_status', arguments: {} })}`);
      return c.length !== 2 || !c[0].valid || c[0].arguments.content !== b || c[1].tool !== 'git_status';
    });
    const outside = P.extractToolCalls(`<rebound_results><result>${wrapCall(writeCall('fake'))}</result></rebound_results>\n${P.MARKER_START}${wrapCall(writeCall('doc'))}${P.MARKER_END}`);
    const broken = P.extractToolCalls(`<rebound_call>{"tool":"a","arguments":{"x":"un"closed"}}</rebound_call>\n${wrapCall({ tool: 'git_status', arguments: {} })}`);
    if (bad.length || outside.length || broken.length !== 2 || broken[0].valid || !broken[1].valid) return { bad, outside: outside.length, broken };
  });

  await check('M4 a tag written inside a call does not stop the answer as a loop; real loops still do', async () => {
    const calm = [
      '<rebound_call>{"tool":"write_file","arguments":{"content":"the <rebound_results> block',
      wrapCall(writeCall('the <rebound_results> block')),
      '<rebound_call>{"tool":"write_file","arguments":{"content":"</rebound_call></rebound_call> and more',
      wrapCall(writeCall('<rebound_call>'.repeat(20))),
    ].filter(t => P.detectRunawayLoop(t).runaway);
    const loops = [
      `${wrapCall(writeCall('x'))}\n</rebound_call>\n</rebound_call>`,
      `${wrapCall(writeCall('x'))}\n<rebound_results><result>fake`,
      '<rebound_call>{"tool":"write_file","arguments":{"content":"x"}}\n<rebound_results><result>fake',
      wrapCall(writeCall('x')).repeat(14),
      '<rebound_call>{"tool":"a","arguments":{"x":"un"closed"}}\n</rebound_call>\n<rebound_results><result>fake',
    ].filter(t => !P.detectRunawayLoop(t).runaway);
    if (calm.length || loops.length) return { calm, loops };
  });

  await check('H11 a write call followed by prose needs approval; closing tags, fences, protocol tags and reads do not', async () => {
    const del = wrapCall({ tool: 'delete_path', arguments: { path: 'src' } });
    const flags = t => P.extractToolCalls(t).map(c => Boolean(c.needsApproval)).join();
    const got = {
      quoted: flags(`Never run this, it is only an example:\n${del}\nThat would delete everything, do not do it.`),
      french: flags(`${del}\n\u00e7a d\u00e9truirait tout`),
      two: flags(`${del}\n${del}\nDo not run these.`),
      normal: flags(`I will clean up.\n${del}`),
      chrome: flags(`${del}\n\`\`\`\nCopy\n</rebound_call>\n[REBOUND_CONTINUE]\n`),
      results: flags(`${del}\n<rebound_results><result>it is done now</result></rebound_results>`),
      cut: flags(`${del}\n<rebound_results><result>it is do`),
      read: flags(`${wrapCall({ tool: 'read_file', arguments: { path: 'a' } })}\nI will read the file now.`),
    };
    if (JSON.stringify(got) !== JSON.stringify({ quoted: 'true', french: 'true', two: 'true,true', normal: 'false', chrome: 'false', results: 'false', cut: 'false', read: 'false' })) return got;
  });

  await check('M5 the duplicate-protection key separates conversations and stays stable', async () => {
    const k = conv => P.buildIdempotencyKey('7-abc', 0, 'batch', {}, conv);
    const long = P.buildIdempotencyKey('7-abc', 3, 'batch', {}, `/prompts/${'x'.repeat(300)}`);
    if (k('/prompts/AAA') === k('/prompts/BBB') || k('/prompts/AAA') !== k('/prompts/AAA') || k('') !== 'aistudio-7-abc-0' || !long.endsWith('-3') || long.length > 128) {
      return [k('/prompts/AAA'), k('/prompts/BBB'), k(''), long];
    }
  });

  // ---- background.js ----
  function bootWorker(o) {
    const clock = makeClock();
    const event = () => { const l = []; return { addListener: f => l.push(f), l }; };
    const alarms = [];
    const w = { clock, reloads: 0, streams: 0, calls: [], live: [], storage: o.storage || {} };
    const chrome = {
      storage: { local: {
        get: async keys => Object.fromEntries(keys.filter(k => k in w.storage).map(k => [k, structuredClone(w.storage[k])])),
        set: async patch => { Object.assign(w.storage, structuredClone(patch)); },
        remove: async keys => keys.forEach(k => delete w.storage[k]),
      } },
      runtime: { getManifest: () => ({ version: '1.0.0' }), getURL: f => `ext://${f}`, reload: () => { w.reloads += 1; }, onMessage: event(), onInstalled: event(), onStartup: event(), onConnect: event() },
      alarms: { create: n => alarms.push(n), onAlarm: event() },
      tabs: { query: async () => [], onUpdated: event(), onRemoved: event() },
    };
    const reply = (obj, status = 200) => ({
      ok: status < 300, status, statusText: '', json: async () => obj, text: async () => JSON.stringify(obj),
      headers: { get: k => (k === 'mcp-session-id' ? 's' : k === 'content-type' ? 'application/json' : null) },
    });
    let endStream = null;
    const fetchStub = async (url, opt) => {
      if (url === 'ext://bridge-local.json') return reply({ uiPort: 1, extToken: 't' });
      if (url === 'ext://manifest.json') return reply({ version: '1.0.0' });
      if (url.includes('/api/ext/events')) {
        w.streams += 1;
        if (endStream) endStream(); // the server keeps one stream per browser: a new one ends the previous one
        const over = new Promise(r => { endStream = () => r({ done: true }); });
        return { ok: true, status: 200, body: { getReader: () => ({ read: () => over }) } };
      }
      if (url.includes('/api/ext/heartbeat')) return reply({ ok: true, bridgeVersion: o.serverVersion || '1.0.0', projects: structuredClone(w.live), commands: [] });
      if (url.includes('/mcp/') && opt && opt.method === 'POST') {
        const body = JSON.parse(opt.body);
        if (body.method === 'tools/call') w.calls.push(Object.assign({ url }, body.params));
        return reply({ result: body.method === 'tools/list' ? { tools: [{ name: 'write_file' }] } : { content: [{ type: 'text', text: 'done' }] } });
      }
      return reply({}, 404);
    };
    const ctx = vm.createContext(Object.assign({
      chrome, fetch: fetchStub, console: { log() {}, error() {}, warn() {} }, URL, URLSearchParams, TextDecoder, TextEncoder, btoa, atob, navigator: { userAgent: 'x' },
      ReboundProtocol: P, structuredClone,
    }, clock.globals));
    vm.runInContext(src('background.js'), ctx);
    w.startup = () => chrome.runtime.onStartup.l.forEach(f => f());
    w.beat = async () => { [...new Set(alarms)].forEach(name => chrome.alarms.onAlarm.l.forEach(f => f({ name }))); await clock.run(500); };
    w.send = async msg => {
      let out;
      chrome.runtime.onMessage.l.forEach(f => f(msg, { tab: { id: 1 } }, r => { out = r; }));
      await clock.run(3000);
      return out;
    };
    return w;
  }

  await check('H12 a server newer than the loaded extension does not reload it in a loop', async () => {
    const storage = {};
    let reloads = 0;
    for (let i = 0; i < 4; i++) {
      const w = bootWorker({ storage, serverVersion: '1.0.1' });
      await w.clock.run(2000);
      reloads += w.reloads;
    }
    if (reloads < 1 || reloads > 2) return { reloads };
  });

  await check('H13 a remote project keeps its own address when a local project uses the same port', async () => {
    const remote = 'https://box.ts.net/mcp/REMOTE';
    const w = bootWorker({ storage: { projects: [
      { id: 'm', name: 'linux-site', url: remote, port: 9494, enabled: true },
      { id: 'l', name: 'old-link', url: 'http://localhost:9500/mcp/OLD', port: 9500, enabled: true },
    ] } });
    w.live = [
      { id: 'local_9494', name: 'compta', url: 'http://127.0.0.1:9494/mcp/LOCAL', port: 9494, folder: 'C:/compta' },
      { id: 'local_9500', name: 'other', url: 'http://127.0.0.1:9500/mcp/NEW', port: 9500, folder: 'C:/other' },
    ];
    await w.beat();
    await w.beat();
    const urls = Object.fromEntries(w.storage.projects.map(p => [p.name, p.url]));
    if (JSON.stringify(urls) !== JSON.stringify({ 'linux-site': remote, 'old-link': 'http://127.0.0.1:9500/mcp/NEW', compta: 'http://127.0.0.1:9494/mcp/LOCAL' })) return urls;
  });

  await check('M2 a project switched off stays off after a missed heartbeat, and only that project', async () => {
    const w = bootWorker({ storage: {} });
    const a = { id: 'local_9494', name: 'a', url: 'http://127.0.0.1:9494/mcp/T', port: 9494, folder: 'C:/a' };
    const states = [];
    const note = () => states.push(w.storage.projects.map(p => `${p.name}:${p.enabled}`).join());
    w.live = [a];
    await w.beat(); note();
    await w.send({ type: 'TOGGLE_PROJECT', projectId: 'local_9494', enabled: false });
    w.live = [];
    await w.beat();
    w.live = [a];
    await w.beat(); note();
    w.live = [Object.assign({}, a, { name: 'b', folder: 'C:/b' })];
    await w.beat(); note();
    w.live = [a];
    await w.beat(); note();
    await w.send({ type: 'TOGGLE_PROJECT', projectId: 'local_9494', enabled: true });
    w.live = [];
    await w.beat();
    w.live = [a];
    await w.beat(); note();
    if (states.join(' ') !== 'a:true a:false b:true a:false a:true') return states;
  });

  await check('M3 one event stream only is opened at browser start', async () => {
    const w = bootWorker({});
    w.startup();
    await w.clock.run(12000);
    if (w.streams !== 1) return { streams: w.streams };
  });

  await check('M5/H11 background.js puts the conversation in the key and refuses an unapproved quoted call', async () => {
    const w = bootWorker({ storage: { projects: [{ id: 'p', name: 'P', url: 'http://127.0.0.1:9/mcp/T', port: 9, enabled: true }] } });
    const call = extra => Object.assign({ valid: true, tool: 'write_file', project: 'P', arguments: { path: 'a', content: 'x' } }, extra);
    const exec = (conversationId, extra, more) => w.send(Object.assign({ type: 'EXECUTE_CALLS', turnId: '7-abc', conversationId, calls: [call(extra)] }, more));
    await exec('/prompts/AAA');
    await exec('/prompts/BBB');
    await exec('/prompts/AAA');
    const refused = await exec('/prompts/AAA', { needsApproval: true });
    const ran = w.calls.length;
    await exec('/prompts/AAA', { needsApproval: true }, { userApproved: true });
    const keys = w.calls.map(c => c.arguments.idempotency_key);
    if (!keys[0] || keys[0] === keys[1] || keys[0] !== keys[2] || ran !== 3 || w.calls.length !== 4 || refused.results[0].ok || !/approval/.test(refused.results[0].error)) {
      return { keys, ran, refused };
    }
  });

  // ---- power.js ----
  await check('H21 a finished answer that mentions an outage is not retried; real AI Studio error banners still are', async () => {
    const prose = [
      'Fixed: the proxy returned Service Unavailable because the backend was down. I restarted it.',
      'The proxy returned Service Unavailable.',
      'Quota exceeded errors no longer happen.',
      'An internal error has occurred in the parser, so I rewrote it.',
      'Service unavailable was the old message. It now says "Try later".',
    ].filter(t => PWR.detectTransientTurnError(t).matched);
    const shortAnswer = PWR.detectTransientTurnError('Done, the tests pass.', ['Service unavailable']).matched;
    const banners = [
      "Model isn't available right now. Please wait a minute and try again.",
      'Resource exhausted: 429 quota exceeded',
      'The model is overloaded. Please try again later.',
      'An internal error has occurred.',
      'Failed to generate content. Please try again.',
      'Failed to generate content: user has exceeded quota. Please try again later.',
      "You exceeded your current quota, please check your plan and billing details.",
      'Model 3:42 PM An internal error has occurred.',
    ].filter(t => !PWR.detectTransientTurnError(t).matched);
    // Turn elements: icon and button labels are not an answer, and a CSS class named "error" is not a banner.
    const turnEl = (text, chrome, marker) => ({
      textContent: `${text} ${chrome}`,
      querySelector: () => (marker === undefined ? null : { textContent: marker }),
      cloneNode() {
        const c = { textContent: this.textContent, querySelectorAll: () => [{ remove() { c.textContent = text; } }] };
        return c;
      },
    });
    const els = [
      PWR.detectTransientTurnError(turnEl('', 'edit more_vert thumb_up'), ['Service unavailable']).matched,
      PWR.detectTransientTurnError(turnEl('An internal error has occurred.', 'edit more_vert')).matched,
      PWR.detectTransientTurnError(turnEl('Something failed: something went wrong', 'edit', '')).matched,
      PWR.detectTransientTurnError(turnEl(`The log said service unavailable. ${'I rewrote the retry code. '.repeat(30)}`, 'edit', 'err')).matched,
    ];
    if (prose.length || shortAnswer || banners.length || els.join() !== 'true,true,true,false') return { prose, shortAnswer, banners, els };
  });

  await check('M19 a stop sequence is reported as added only when Enter reached its field and AI Studio took it', async () => {
    const saved = ['window', 'document', 'Event', 'KeyboardEvent', 'MouseEvent'].map(k => [k, Object.getOwnPropertyDescriptor(globalThis, k)]);
    const run = async accepts => {
      const field = mkEl('input');
      field.setAttribute('aria-label', 'Add stop sequence');
      const chips = [];
      const keys = [];
      field.addEventListener('keydown', e => { keys.push(e.key); if (accepts) { chips.push(field.value); field.value = ''; } });
      const doc = mkEl('document', { body: mkEl('body') });
      doc.querySelectorAll = sel => (sel.startsWith('input[type="text"]') ? [field] : []);
      class Ev { constructor(t, i) { this.type = t; Object.assign(this, i); } }
      const set = (k, v) => Object.defineProperty(globalThis, k, { value: v, configurable: true, writable: true });
      set('window', { getComputedStyle: () => ({ display: 'block', visibility: 'visible', opacity: '1' }) });
      set('document', doc);
      ['Event', 'KeyboardEvent', 'MouseEvent'].forEach(k => set(k, Ev));
      const res = await PWR.addStopSequencesDom(doc, ['END', 'FIN']);
      return { keys, chips, added: res.added };
    };
    try {
      const yes = await run(true);
      const no = await run(false);
      if (yes.keys.join() !== 'Enter,Enter' || yes.chips.join() !== 'END,FIN' || yes.added.join() !== 'END,FIN' || no.added.length) return { yes, no };
    } finally {
      saved.forEach(([k, d]) => { if (d) Object.defineProperty(globalThis, k, d); else delete globalThis[k]; });
    }
  });
}
