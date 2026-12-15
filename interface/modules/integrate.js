// Lazy-loaded native ES module for the Integrate tab (zero bundler, served by Rust UI server).
let integrerCatActive = 0;
let integrerMcpTab = 0;
let integrerFmtTab = 0;
let integrerSrvTab = 0;
let integrerSelectedPort = 0;

const integrerBuilderState = {
  mode: 'single',
  widget: 'studio',
  modules: ['kpis', 'activity', 'terminal'],
  project: '',
  chrome: 'none',
  bg: 'theme',
  theme: '',
  density: 'compact',
  readonly: true,
  autoResize: true,
  group: '',
  tokenMode: 'ro',
  size: 'card',
};

const WEB_AI_CLIENTS = [
  { label: 'Claude.ai', url: 'https://claude.ai/settings/connectors' },
  { label: 'ChatGPT', url: 'https://chatgpt.com/#settings/Connectors' },
  { label: 'Gemini Web', url: 'https://gemini.google.com/app' },
  { label: 'Grok', url: 'https://grok.com' },
  { label: 'Mistral Le Chat', url: 'https://chat.mistral.ai' },
  { label: 'Perplexity', url: 'https://www.perplexity.ai' },
];

const INTEGRER_WIDGET_DEFS = [
  { id: 'studio', key: 'ui.integrate.w_studio' },
  { id: 'editor', key: 'ui.integrate.w_editor' },
  { id: 'terminal', key: 'ui.integrate.w_terminal' },
  { id: 'tree', key: 'ui.integrate.w_tree' },
  { id: 'preview', key: 'ui.integrate.w_preview' },
  { id: 'activity', key: 'ui.integrate.w_activity' },
  { id: 'changes', key: 'ui.integrate.w_changes' },
  { id: 'live-strip', key: 'ui.integrate.w_live_strip' },
  { id: 'projects', key: 'ui.integrate.w_projects' },
  { id: 'kpis', key: 'ui.integrate.w_kpis' },
  { id: 'permissions', key: 'ui.integrate.w_permissions' },
  { id: 'calls', key: 'ui.integrate.w_calls' },
  { id: 'multi', key: 'ui.integrate.w_multi' },
  { id: 'doctor', key: 'ui.integrate.w_doctor' },
  { id: 'full', key: 'ui.integrate.w_full' },
];

const INTEGRER_COMPOSABLE = [
  'live-strip', 'kpis', 'projects', 'editor', 'tree', 'terminal',
  'preview', 'activity', 'changes', 'permissions', 'calls',
];

const INTEGRER_SIZE_PRESETS = {
  card: { w: '360px', h: '420px' },
  sidebar: { w: '320px', h: '640px' },
  portrait: { w: '390px', h: '700px' },
  wide: { w: '100%', h: '520px' },
  banner: { w: '100%', h: '64px' },
};

let _integrerRenderSeq = 0;

function makeDetailsCard(summaryText, open = false) {
  const det = document.createElement('details');
  det.className = 'integrer-details';
  det.open = open;
  const sum = Object.assign(document.createElement('summary'), {
    className: 'integrer-details-sum',
    textContent: summaryText,
  });
  const body = Object.assign(document.createElement('div'), {
    className: 'integrer-details-body',
  });
  det.append(sum, body);
  return { det, body };
}

export async function rendrePanneauIntegrer(ctx) {
  const { $, api, t, toast, animerCopie, creerIconeProjet, nomDossier, JETON, instancePort, dernierMcp } = ctx;
  const cont = $('#integrer-blocs');
  if (!cont) return;
  const renderSeq = ++_integrerRenderSeq;

  const targetPort = integrerSelectedPort || instancePort || 0;
  let snips = null;
  try { snips = await api('snippets' + (targetPort ? '?port=' + targetPort : '')); }
  catch {
    const u = (dernierMcp && dernierMcp.lien) || '';
    const s = (dernierMcp && dernierMcp.lienSse) || '';
    const base = location.origin;
    snips = {
      mcpUrl: u,
      sseUrl: s,
      claudeDesktop: u ? JSON.stringify({ mcpServers: { 'rebound-mcp': { type: 'http', url: u } } }, null, 2) : '',
      vscode: u ? JSON.stringify({ servers: { 'rebound-mcp': { type: 'http', url: u } } }, null, 2) : '',
      uiPort: Number(location.port || 9490),
      uiConfiguredPort: 0,
      uiHost: '127.0.0.1',
      uiBaseUrl: base,
      readOnlyToken: '',
      hasReadOnlyToken: false,
      embedOrigins: '',
      corsOrigins: '',
      allowedHosts: '',
      embedScriptUrl: `${base}/embed.js`,
      summaryUrl: `${base}/api/widgets/summary`,
      eventsUrl: `${base}/api/events`,
      projects: [],
    };
  }
  if (renderSeq !== _integrerRenderSeq) return;

  const copyText = async (txt, btn) => {
    if (!txt) return;
    try { await navigator.clipboard.writeText(txt); animerCopie(btn); toast(t('ui.session.connect_copied')); }
    catch { toast(t('ui.studio.copy_failed'), true); }
  };

  // Unified header: 4 category tabs + live project switcher
  const headBar = Object.assign(document.createElement('div'), { className: 'integrer-head-bar' });
  const catRow = Object.assign(document.createElement('div'), { className: 'integrer-cat-tabs', role: 'tablist' });
  const catBody = Object.assign(document.createElement('div'), { className: 'integrer-body' });

  const activeProjDir = (dernierMcp && dernierMcp.enMarche && dernierMcp.dossier) ? dernierMcp.dossier : '';
  const allProjects = Array.isArray(snips.projects) ? snips.projects : [];
  const activeProjects = allProjects.filter(p => p && p.active && p.port);

  const projSwitchWrap = Object.assign(document.createElement('div'), { className: 'integrer-proj-switch' });
  if (activeProjects.length > 0) {
    if (activeProjDir) projSwitchWrap.append(creerIconeProjet(activeProjDir, 'integrer-proj-ico', 16));
    const pSel = Object.assign(document.createElement('select'), {
      className: 'select-compact',
      'aria-label': t('ui.integrate.project_label'),
    });
    const curPort = Number(targetPort || (dernierMcp && dernierMcp.port) || activeProjects[0].port || 0);
    for (const p of activeProjects) {
      pSel.add(new Option(`${p.name} (:${p.port})`, String(p.port), Number(p.port) === curPort, Number(p.port) === curPort));
    }
    pSel.addEventListener('change', () => {
      integrerSelectedPort = Number(pSel.value || 0);
      rendrePanneauIntegrer(ctx);
    });
    projSwitchWrap.append(pSel);
  } else if (activeProjDir) {
    const banner = Object.assign(document.createElement('div'), { className: 'integrer-proj-banner', title: activeProjDir });
    banner.append(
      creerIconeProjet(activeProjDir, 'integrer-proj-ico', 16),
      Object.assign(document.createElement('strong'), { textContent: nomDossier(activeProjDir) }),
      Object.assign(document.createElement('span'), { className: 'doux', textContent: dernierMcp.port ? `:${dernierMcp.port}` : '' })
    );
    projSwitchWrap.append(banner);
  }

  const catDefs = [
    t('ui.integrate.cat_mcp'),
    t('ui.integrate.tab_aistudio'),
    t('ui.integrate.cat_widgets'),
    t('ui.integrate.cat_servers'),
  ];

  // ---- TAB 0: MCP Clients (Hero URL + Web AI quick links + Focused Client Snippet Picker) ----
  const renderMcpPane = () => {
    const wrap = Object.assign(document.createElement('div'), { className: 'integrer-stack' });
    const linkFallbackMsg = (snips && snips.linkError) || t('ui.session.link_pending');
    const hasLink = Boolean(snips && snips.mcpUrl);

    // 1. Hero MCP URL Card + Web AI quick links
    const heroCard = Object.assign(document.createElement('div'), { className: 'integrer-item integrer-hero' });
    const heroTop = Object.assign(document.createElement('div'), { className: 'integrer-entete' });
    heroTop.append(Object.assign(document.createElement('strong'), { textContent: t('ui.integrate.tab_mcp') }));
    if (hasLink) {
      const bCopyUrl = Object.assign(document.createElement('button'), {
        type: 'button',
        className: 'mini-btn principal',
        textContent: t('ui.integrate.copy'),
      });
      bCopyUrl.addEventListener('click', () => copyText(snips.mcpUrl, bCopyUrl));
      heroTop.append(bCopyUrl);
    } else {
      const bGoProj = Object.assign(document.createElement('button'), {
        type: 'button',
        className: 'mini-btn principal',
        textContent: t('ui.tab.projects'),
      });
      bGoProj.addEventListener('click', () => {
        document.querySelector('[data-onglet="lancer"]')?.click();
      });
      heroTop.append(bGoProj);
    }
    const heroHint = Object.assign(document.createElement('p'), {
      className: 'aide doux',
      textContent: hasLink ? t('ui.integrate.web_ai_hint') : linkFallbackMsg,
    });
    heroCard.append(heroTop, heroHint);
    if (hasLink) {
      heroCard.append(Object.assign(document.createElement('pre'), {
        className: 'integrer-pre integrer-pre-url',
        textContent: snips.mcpUrl,
      }));
    }

    const webLinksRow = Object.assign(document.createElement('div'), { className: 'guide-connect-links' });
    for (const cli of WEB_AI_CLIENTS) {
      webLinksRow.append(Object.assign(document.createElement('a'), {
        className: 'mini-btn',
        href: cli.url,
        target: '_blank',
        rel: 'noopener',
        textContent: `${cli.label} ↗`,
      }));
    }
    heroCard.append(webLinksRow);
    wrap.append(heroCard);

    // 2. Desktop & CLI Client Snippet Picker (1 focused snippet at a time — zero wall of 7 boxes)
    const clientSections = [
      { id: 'claude', titre: t('ui.integrate.tab_claude'), val: snips.claudeDesktop || '', aide: t('ui.integrate.claude_desktop_hint') },
      { id: 'claude_code', titre: t('ui.integrate.tab_claude_code'), val: snips.claudeCodeCli || '', aide: t('ui.integrate.claude_code_hint') },
      { id: 'vscode', titre: t('ui.integrate.tab_vscode'), val: snips.vscode || '', aide: '' },
      { id: 'codex', titre: t('ui.integrate.tab_codex'), val: snips.codexToml || '', aide: t('ui.integrate.codex_hint') },
      { id: 'gemini_cli', titre: t('ui.integrate.tab_gemini_cli'), val: snips.geminiCli || '', aide: t('ui.integrate.gemini_cli_hint') },
      { id: 'sse', titre: t('ui.integrate.tab_sse'), val: snips.sseUrl || '', aide: '' },
    ];

    const cliCard = Object.assign(document.createElement('div'), { className: 'integrer-item' });
    const cliTabs = Object.assign(document.createElement('div'), { className: 'integrer-tabs', role: 'tablist' });
    const cliHead = Object.assign(document.createElement('div'), { className: 'integrer-entete' });
    const cliTitle = document.createElement('strong');
    const bCopyCli = Object.assign(document.createElement('button'), {
      type: 'button',
      className: 'mini-btn principal',
      textContent: t('ui.integrate.copy'),
    });
    const cliHint = Object.assign(document.createElement('p'), { className: 'aide doux' });
    const cliPre = Object.assign(document.createElement('pre'), { className: 'integrer-pre' });
    cliHead.append(cliTitle, bCopyCli);

    const showClient = idx => {
      if (idx < 0 || idx >= clientSections.length) idx = 0;
      integrerMcpTab = idx;
      const sec = clientSections[idx];
      for (const [i, btn] of [...cliTabs.children].entries()) btn.setAttribute('aria-selected', String(i === idx));
      const empty = !sec.val;
      cliTitle.textContent = sec.titre;
      cliHint.hidden = !sec.aide;
      cliHint.textContent = sec.aide || '';
      cliPre.textContent = empty ? linkFallbackMsg : sec.val;
      bCopyCli.disabled = empty;
    };

    bCopyCli.addEventListener('click', () => {
      const sec = clientSections[integrerMcpTab];
      if (sec && sec.val) copyText(sec.val, bCopyCli);
    });

    cliTabs.replaceChildren(...clientSections.map((sec, idx) => {
      const b = Object.assign(document.createElement('button'), {
        type: 'button',
        role: 'tab',
        className: 'integrer-tab-btn',
        textContent: sec.titre,
      });
      b.addEventListener('click', () => showClient(idx));
      return b;
    }));

    cliCard.append(cliTabs, cliHead, cliHint, cliPre);
    wrap.append(cliCard);
    showClient(integrerMcpTab);
    catBody.replaceChildren(wrap);
  };

  // ---- TAB 1: Google AI Studio & Gemini Web (Clean Connection Card + Collapsible Presets/Swarm/Extension) ----
  const renderAiStudioPane = () => {
    const linkFallbackMsg = (snips && snips.linkError) || t('ui.session.link_pending');
    const aiStudioHint = t('ui.integrate.aistudio_hint', { dir: (snips && snips.aiStudioExtDir) || 'extensions/aistudio-bridge' });
    const aiStudioVal = (snips && (snips.aiStudioBundle || snips.localMcpUrl || snips.mcpUrl)) || '';

    const wrap = Object.assign(document.createElement('div'), { className: 'integrer-stack' });

    // Card 1: Direct zero-extension connection + browser list + attached tabs
    const directCard = Object.assign(document.createElement('div'), { className: 'integrer-item' });
    const dTop = Object.assign(document.createElement('div'), { className: 'integrer-entete' });
    const dTitle = Object.assign(document.createElement('strong'), { textContent: t('ui.integrate.aistudio_direct_title') });
    const dState = Object.assign(document.createElement('span'), { className: 'aistudio-cdp-pill off', textContent: '...' });
    dTop.append(dTitle, dState);
    const dDesc = Object.assign(document.createElement('p'), { className: 'aide doux', textContent: t('ui.integrate.aistudio_direct_desc') });

    const dActions = Object.assign(document.createElement('div'), { className: 'integrer-ro-row' });
    const bSel = Object.assign(document.createElement('select'), { className: 'input-compact', 'aria-label': t('ui.integrate.aistudio_browser_label') });
    bSel.add(new Option(t('ui.integrate.aistudio_browser_auto'), 'auto'));
    const bRefWins = Object.assign(document.createElement('button'), {
      type: 'button',
      className: 'mini-btn',
      textContent: '↻',
      title: t('ui.integrate.aistudio_refresh_btn'),
    });
    const bAttach = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn principal', textContent: t('ui.integrate.aistudio_attach_btn') });
    const bLaunch = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.integrate.aistudio_launch_btn') });
    const bDisc = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn danger', hidden: true, textContent: t('ui.integrate.aistudio_disconnect_btn') });
    dActions.append(bSel, bRefWins, bAttach, bLaunch, bDisc);

    const dDiag = Object.assign(document.createElement('div'), { className: 'aistudio-wins aistudio-diag', hidden: true });
    const dWins = Object.assign(document.createElement('div'), { className: 'aistudio-wins', hidden: true });
    const dErr = Object.assign(document.createElement('p'), { className: 'aide', hidden: true });
    directCard.append(dTop, dDesc, dActions, dDiag, dWins, dErr);

    // Card 2: Live Actions & Surfaces (only shown when connected)
    const pwrBox = Object.assign(document.createElement('div'), { className: 'integrer-item', hidden: true });
    const pwrTop = Object.assign(document.createElement('div'), { className: 'integrer-entete' });
    const pwrTitle = Object.assign(document.createElement('strong'), { textContent: t('ui.integrate.aistudio_power_title') });
    const pwrTel = Object.assign(document.createElement('span'), { className: 'doux', textContent: '' });
    pwrTop.append(pwrTitle, pwrTel);
    const pwrCtxTrack = Object.assign(document.createElement('div'), { className: 'aistudio-ctx-track', hidden: true });
    const pwrCtxFill = Object.assign(document.createElement('span'), { className: 'aistudio-ctx-fill' });
    pwrCtxTrack.append(pwrCtxFill);

    const pwrSurfs = Object.assign(document.createElement('div'), { className: 'integrer-ro-row' });
    const mkSurfBtn = (surf, key) => {
      const b = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t(key) });
      b.addEventListener('click', async () => {
        b.disabled = true;
        try {
          const r = await api('action', { nom: 'aistudio-open-surface', surface: surf });
          if (r && r.status) paintStatus(r.status);
          toast(r && r.ok ? t('ui.integrate.aistudio_surface_opened') : ((r && r.error) || 'Error'), !(r && r.ok));
        } finally { b.disabled = false; }
      });
      return b;
    };
    pwrSurfs.append(
      mkSurfBtn('gemini', 'ui.integrate.aistudio_open_gemini'),
      mkSurfBtn('compare', 'ui.integrate.aistudio_open_compare'),
      mkSurfBtn('build', 'ui.integrate.aistudio_open_build'),
      mkSurfBtn('live', 'ui.integrate.aistudio_open_live'),
      mkSurfBtn('speech', 'ui.integrate.aistudio_open_speech'),
      mkSurfBtn('agents', 'ui.integrate.aistudio_open_agents')
    );

    const swarmDet = makeDetailsCard(t('ui.integrate.aistudio_swarm_launch'), false);
    const swTa = Object.assign(document.createElement('textarea'), {
      className: 'aistudio-swarm-ta',
      rows: 2,
      placeholder: t('ui.integrate.aistudio_swarm_ph'),
    });
    const swCtrl = Object.assign(document.createElement('div'), { className: 'integrer-ro-row' });
    const swWtLbl = Object.assign(document.createElement('label'), { className: 'perm-auto-lbl' });
    const swWtCb = Object.assign(document.createElement('input'), { type: 'checkbox', checked: true });
    swWtLbl.append(swWtCb, Object.assign(document.createElement('span'), { textContent: t('ui.integrate.aistudio_swarm_wt') }));
    const swCmpLbl = Object.assign(document.createElement('label'), { className: 'perm-auto-lbl' });
    const swCmpCb = Object.assign(document.createElement('input'), { type: 'checkbox', checked: true });
    swCmpLbl.append(swCmpCb, Object.assign(document.createElement('span'), { textContent: t('ui.integrate.aistudio_swarm_cmp') }));
    const bSwarmGo = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn principal', textContent: t('ui.integrate.aistudio_swarm_launch') });
    const bSwarmStop = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn danger', hidden: true, textContent: t('ui.integrate.aistudio_swarm_stop') });
    swCtrl.append(swWtLbl, swCmpLbl, bSwarmGo, bSwarmStop);
    const swList = Object.assign(document.createElement('div'), { className: 'doux aistudio-win-note', hidden: true });
    swarmDet.body.append(swTa, swCtrl, swList);
    pwrBox.append(pwrTop, pwrCtxTrack, pwrSurfs, swarmDet.det);

    bSwarmGo.addEventListener('click', async () => {
      const tasks = swTa.value.split(/\r?\n/).map(s => s.trim()).filter(Boolean);
      if (!tasks.length) { toast(t('ui.integrate.aistudio_swarm_empty'), true); return; }
      bSwarmGo.disabled = true;
      try {
        const r = await api('action', {
          nom: 'aistudio-swarm-spawn',
          project: activeProjDir ? nomDossier(activeProjDir) : '',
          tasks,
          useWorktrees: !!swWtCb.checked,
          openCompare: !!swCmpCb.checked,
        });
        if (r && r.status) paintStatus(r.status);
        toast(r && r.ok ? t('ui.integrate.aistudio_swarm_ok', { count: String((r.result && r.result.count) || tasks.length) }) : ((r && r.error) || 'Error'), !(r && r.ok));
      } finally { bSwarmGo.disabled = false; }
    });
    bSwarmStop.addEventListener('click', async () => {
      bSwarmStop.disabled = true;
      try {
        const r = await api('action', { nom: 'aistudio-swarm-stop' });
        if (r && r.status) paintStatus(r.status);
        toast(t('ui.integrate.aistudio_swarm_stopped'));
      } finally { bSwarmStop.disabled = false; }
    });

    // Collapsible 1: Bridge Presets & Options (clean by default)
    const presetDet = makeDetailsCard(t('ui.integrate.aistudio_presets_title'), false);
    const prConnRow = Object.assign(document.createElement('div'), { className: 'integrer-ro-row' });
    const pWrap = Object.assign(document.createElement('label'), { className: 'perm-auto-lbl' });
    const pCb = Object.assign(document.createElement('input'), { type: 'checkbox', checked: false });
    pWrap.append(pCb, Object.assign(document.createElement('span'), { textContent: t('ui.integrate.aistudio_persistent_label') }));
    const aaWrap = Object.assign(document.createElement('label'), { className: 'perm-auto-lbl' });
    const aaCb = Object.assign(document.createElement('input'), { type: 'checkbox', checked: false });
    aaWrap.append(aaCb, Object.assign(document.createElement('span'), { textContent: t('ui.integrate.aistudio_auto_approve_label') }));
    prConnRow.append(pWrap, aaWrap);

    const prRow1 = Object.assign(document.createElement('div'), { className: 'integrer-ro-row' });
    const modeSel = Object.assign(document.createElement('select'), { className: 'input-compact', 'aria-label': t('ui.integrate.aistudio_mode_label') });
    modeSel.add(new Option(t('ui.integrate.aistudio_mode_full'), 'full_auto'));
    modeSel.add(new Option(t('ui.integrate.aistudio_mode_read'), 'read_auto'));
    modeSel.add(new Option(t('ui.integrate.aistudio_mode_manual'), 'manual'));
    const turnSel = Object.assign(document.createElement('select'), { className: 'input-compact', 'aria-label': t('ui.integrate.aistudio_turns_label') });
    for (const [val, lbl] of [['10', '10'], ['25', '25'], ['50', '50'], ['100', '100'], ['0', t('ui.integrate.aistudio_turns_unlimited')]]) {
      turnSel.add(new Option(`${t('ui.integrate.aistudio_turns_label')}: ${lbl}`, val));
    }
    const delaySel = Object.assign(document.createElement('select'), { className: 'input-compact', 'aria-label': t('ui.integrate.aistudio_delay_label') });
    for (const ms of [0, 120, 400, 1000]) delaySel.add(new Option(`${t('ui.integrate.aistudio_delay_label')}: ${ms}ms`, String(ms)));
    const budgetSel = Object.assign(document.createElement('select'), { className: 'input-compact', 'aria-label': t('ui.integrate.aistudio_budget_label') });
    for (const [val, lbl] of [['120000', '120k'], ['220000', '220k'], ['400000', '400k'], ['650000', '650k']]) {
      budgetSel.add(new Option(`${t('ui.integrate.aistudio_budget_label')}: ${lbl}`, val));
    }
    prRow1.append(modeSel, turnSel, delaySel, budgetSel);

    const prRow2 = Object.assign(document.createElement('div'), { className: 'integrer-ro-row' });
    const mkPrCb = (key, defVal) => {
      const lbl = Object.assign(document.createElement('label'), { className: 'perm-auto-lbl' });
      const cb = Object.assign(document.createElement('input'), { type: 'checkbox', checked: defVal });
      lbl.append(cb, Object.assign(document.createElement('span'), { textContent: t(key) }));
      return { lbl, cb };
    };
    const vcOpt = mkPrCb('ui.integrate.aistudio_vcursor_label', true);
    const asOpt = mkPrCb('ui.integrate.aistudio_autosubmit_label', true);
    const apOpt = mkPrCb('ui.integrate.aistudio_autopilot_label', true);
    const autoMaxOpt = mkPrCb('ui.integrate.aistudio_automax_label', true);
    const autoRetryOpt = mkPrCb('ui.integrate.aistudio_autoretry_label', true);
    const autoWrapOpt = mkPrCb('ui.integrate.aistudio_autowrap_label', true);
    prRow2.append(vcOpt.lbl, asOpt.lbl, apOpt.lbl, autoMaxOpt.lbl, autoRetryOpt.lbl, autoWrapOpt.lbl);
    presetDet.body.append(prConnRow, prRow1, prRow2);

    const saveBridgePresets = async () => {
      try {
        const r = await api('action', {
          nom: 'aistudio-prefs',
          bridgeSettings: {
            mode: modeSel.value || 'full_auto',
            maxConsecutiveTurns: Number(turnSel.value),
            turnDelayMs: Number(delaySel.value),
            resultBudgetChars: Number(budgetSel.value),
            virtualCursor: !!vcOpt.cb.checked,
            autoSubmitSeed: !!asOpt.cb.checked,
            autoPilot: !!apOpt.cb.checked,
            autoMaxOutput: !!autoMaxOpt.cb.checked,
            autoRetryErrors: !!autoRetryOpt.cb.checked,
            autoWrapUpEnabled: !!autoWrapOpt.cb.checked,
          },
        });
        if (r && r.status) paintStatus(r.status);
        toast(t('ui.integrate.aistudio_presets_saved'));
      } catch { /* ignore */ }
    };
    for (const el of [modeSel, turnSel, delaySel, budgetSel, vcOpt.cb, asOpt.cb, apOpt.cb, autoMaxOpt.cb, autoRetryOpt.cb, autoWrapOpt.cb]) {
      el.addEventListener('change', saveBridgePresets);
    }

    const inspectUrlForBrowser = (fam) => {
      if (fam === 'brave') return 'brave://inspect/#remote-debugging';
      if (fam === 'edge') return 'edge://inspect/#remote-debugging';
      if (fam === 'vivaldi') return 'vivaldi://inspect/#remote-debugging';
      return 'chrome://inspect/#remote-debugging';
    };

    const normalizeBrowserFamily = (name) => {
      const low = String(name || '').trim().toLowerCase();
      if (!low) return '';
      if (low.includes('edge')) return 'edge';
      if (low.includes('brave')) return 'brave';
      if (low.includes('vivaldi')) return 'vivaldi';
      if (low.includes('chromium')) return 'chromium';
      if (low.includes('chrome')) return 'chrome';
      return low;
    };

    let currentAutoLink = [];

    const renderBrowserDiag = (st) => {
      const installed = Array.isArray(st.installedBrowsers) ? st.installedBrowsers : [];
      const det = Array.isArray(st.detectedBrowsers) ? st.detectedBrowsers : [];
      const conns = Array.isArray(st.connectedBrowsers) ? st.connectedBrowsers : [];
      if (Array.isArray(st.autoLinkBrowsers)) currentAutoLink = [...st.autoLinkBrowsers];
      const autoLinkSet = new Set(currentAutoLink);
      const seenFam = new Set();
      const rows = [];
      for (const b of installed) {
        const fam = normalizeBrowserFamily(b.id || b.name);
        if (!fam || seenFam.has(fam)) continue;
        seenFam.add(fam);
        const liveHit = det.find(d => normalizeBrowserFamily(d.browser) === fam);
        const connHit = conns.find(c => normalizeBrowserFamily(c.family || c.browser) === fam && (c.connected || c.running));
        rows.push({
          name: b.name || fam, fam, ready: Boolean(liveHit),
          port: (connHit && connHit.cdpPort) || (liveHit ? liveHit.port : 0),
          connected: Boolean(connHit && connHit.connected),
          connTabs: connHit ? Number(connHit.attachedTabs || 0) : 0,
          connKey: connHit ? connHit.key : '',
          inspectUrl: inspectUrlForBrowser(fam),
        });
      }
      for (const d of det) {
        const fam = normalizeBrowserFamily(d.browser);
        if (fam && seenFam.has(fam)) continue;
        if (fam) seenFam.add(fam);
        const connHit = conns.find(c => normalizeBrowserFamily(c.family || c.browser) === fam && (c.connected || c.running));
        rows.push({
          name: d.browser || 'Browser', fam: fam || 'chrome', ready: true,
          port: d.port || 0, connected: Boolean(connHit && connHit.connected),
          connTabs: connHit ? Number(connHit.attachedTabs || 0) : 0,
          connKey: connHit ? connHit.key : '',
          inspectUrl: inspectUrlForBrowser(fam || 'chrome'),
        });
      }
      dDiag.hidden = false;
      dDiag.replaceChildren();
      dDiag.append(Object.assign(document.createElement('div'), {
        className: 'aistudio-wins-hdr',
        textContent: t('ui.integrate.aistudio_diag_title'),
      }));
      if (!rows.length) {
        dDiag.append(Object.assign(document.createElement('p'), {
          className: 'aide doux aistudio-win-note',
          textContent: t('ui.integrate.aistudio_diag_none'),
        }));
        return;
      }
      let hasInactive = false;
      for (const row of rows) {
        const line = Object.assign(document.createElement('div'), { className: 'aistudio-win-row' });
        const info = Object.assign(document.createElement('div'), { className: 'aistudio-win-info' });
        const alLbl = Object.assign(document.createElement('label'), {
          className: 'perm-auto-lbl',
          title: t('ui.integrate.aistudio_autolink_tip', { browser: row.name }),
        });
        const alCb = Object.assign(document.createElement('input'), { type: 'checkbox', checked: autoLinkSet.has(row.fam) });
        alCb.addEventListener('change', async () => {
          const next = new Set(currentAutoLink);
          if (alCb.checked) next.add(row.fam);
          else next.delete(row.fam);
          currentAutoLink = [...next];
          try {
            const r = await api('action', {
              nom: 'aistudio-prefs',
              browser: bSel.value || 'auto',
              persistent: !!pCb.checked,
              autoApproveCdpPrompt: !!aaCb.checked,
              autoLinkBrowsers: currentAutoLink,
            });
            if (r && r.status) paintStatus(r.status);
            if (alCb.checked && row.ready && !row.connected) {
              const cr = await api('action', {
                nom: 'aistudio-connect', browser: row.fam, autoOpen: false, persistent: true, autoApproveCdpPrompt: !!aaCb.checked,
              });
              if (cr && cr.status) paintStatus(cr.status);
            }
          } catch { /* ignore */ }
        });
        alLbl.append(alCb, Object.assign(document.createElement('strong'), { className: 'aistudio-win-title', textContent: row.name }));
        const badge = Object.assign(document.createElement('span'), {
          className: 'aistudio-cdp-pill ' + (row.connected || row.ready ? 'ready' : 'off'),
          textContent: row.connected
            ? t('ui.integrate.aistudio_browser_linked', { tabs: String(row.connTabs) })
            : row.ready ? t('ui.integrate.aistudio_cdp_ready') + (row.port ? ' :' + row.port : '') : t('ui.integrate.aistudio_cdp_off'),
        });
        info.append(alLbl, badge);
        line.append(info);
        if (row.connected) {
          const bDiscOne = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.integrate.aistudio_disconnect_one') });
          bDiscOne.addEventListener('click', async () => {
            bDiscOne.disabled = true;
            try {
              const r = await api('action', { nom: 'aistudio-disconnect', browser: row.connKey || row.fam });
              if (r && r.status) paintStatus(r.status);
            } finally { bDiscOne.disabled = false; }
          });
          line.append(bDiscOne);
        } else if (row.ready) {
          const bConnOne = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn principal', textContent: t('ui.integrate.aistudio_connect_one') });
          bConnOne.addEventListener('click', async () => {
            bConnOne.disabled = true;
            try {
              const r = await api('action', {
                nom: 'aistudio-connect', browser: row.fam, autoOpen: false,
                persistent: !!pCb.checked || autoLinkSet.has(row.fam), autoApproveCdpPrompt: !!aaCb.checked,
              });
              if (r && r.status) paintStatus(r.status);
              if (r && !r.ok) toast((r && r.error) || 'Connection failed', true);
            } finally { bConnOne.disabled = false; }
          });
          line.append(bConnOne);
        } else {
          hasInactive = true;
          const urlCode = Object.assign(document.createElement('code'), { className: 'aistudio-inspect-url', textContent: row.inspectUrl });
          const bCopyUrl = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.integrate.aistudio_copy_inspect') });
          bCopyUrl.addEventListener('click', () => copyText(row.inspectUrl, bCopyUrl));
          line.append(urlCode, bCopyUrl);
        }
        dDiag.append(line);
      }
      dDiag.append(Object.assign(document.createElement('p'), {
        className: 'aide doux aistudio-win-note',
        textContent: hasInactive ? t('ui.integrate.aistudio_diag_help') : t('ui.integrate.aistudio_autolink_help'),
      }));
    };

    const renderAttachedTabs = (st) => {
      const tabs = Array.isArray(st.attachedTabList) ? st.attachedTabList : [];
      if (!st.connected) { dWins.hidden = true; dWins.replaceChildren(); return; }
      dWins.hidden = false;
      dWins.replaceChildren();
      if (!tabs.length) {
        dWins.append(Object.assign(document.createElement('p'), { className: 'aide doux aistudio-win-note', textContent: t('ui.integrate.aistudio_no_tabs_hint') }));
        return;
      }
      dWins.append(Object.assign(document.createElement('div'), { className: 'aistudio-wins-hdr', textContent: t('ui.integrate.aistudio_attached_tabs_label') }));
      const list = Object.assign(document.createElement('div'), { className: 'aistudio-tab-chips' });
      for (const tab of tabs) {
        const isGemini = /gemini\.google\.com/i.test(String(tab.url || ''));
        const chip = Object.assign(document.createElement('span'), { className: 'aistudio-tab-chip' });
        chip.append(
          Object.assign(document.createElement('span'), {
            className: 'aistudio-win-prof ' + (isGemini ? 'gemini' : 'aistudio'),
            textContent: (tab.browser ? tab.browser + ' · ' : '') + (isGemini ? 'Gemini Web' : 'AI Studio'),
          }),
          Object.assign(document.createElement('span'), {
            className: 'aistudio-win-title',
            textContent: tab.title || (isGemini ? 'Gemini Web' : 'Google AI Studio'),
          })
        );
        list.append(chip);
      }
      dWins.append(list);
    };

    const syncBrowserSelect = (st) => {
      const installed = Array.isArray(st.installedBrowsers) ? st.installedBrowsers : [];
      const det = Array.isArray(st.detectedBrowsers) ? st.detectedBrowsers : [];
      const wanted = st.selectedBrowser || bSel.value || 'auto';
      const seenIds = new Set(['auto']);
      const seenFamilies = new Set();
      const opts = [{ v: 'auto', l: t('ui.integrate.aistudio_browser_auto') }];
      const readyLbl = t('ui.integrate.aistudio_cdp_ready');
      for (const b of installed) {
        const id = String(b.id || '').toLowerCase();
        const fam = normalizeBrowserFamily(id || b.name);
        if (!id || seenIds.has(id) || (fam && seenFamilies.has(fam))) continue;
        seenIds.add(id);
        if (fam) seenFamilies.add(fam);
        const liveHit = det.find(d => normalizeBrowserFamily(d.browser) === fam);
        opts.push({ v: id, l: liveHit ? b.name + ' (' + readyLbl + ')' : b.name });
      }
      for (const d of det) {
        const fam = normalizeBrowserFamily(d.browser);
        if (fam && seenFamilies.has(fam)) continue;
        const val = 'port:' + d.port;
        if (seenIds.has(val)) continue;
        seenIds.add(val);
        if (fam) seenFamilies.add(fam);
        opts.push({ v: val, l: (d.browser || 'Browser') + ' (' + readyLbl + ')' });
      }
      const sig = opts.map(o => o.v + ':' + o.l).join('|');
      if (bSel.dataset.sig !== sig) {
        bSel.dataset.sig = sig;
        bSel.replaceChildren(...opts.map(o => new Option(o.l, o.v)));
      }
      if ([...bSel.options].some(o => o.value === wanted)) bSel.value = wanted;
      if (typeof st.persistent === 'boolean' && document.activeElement !== pCb) pCb.checked = st.persistent;
      if (typeof st.autoApproveCdpPrompt === 'boolean' && document.activeElement !== aaCb) aaCb.checked = st.autoApproveCdpPrompt;
      const bs = st.bridgeSettings;
      if (bs && typeof bs === 'object') {
        if (bs.mode && document.activeElement !== modeSel && [...modeSel.options].some(o => o.value === bs.mode)) modeSel.value = bs.mode;
        if (typeof bs.maxConsecutiveTurns === 'number' && document.activeElement !== turnSel) {
          const vStr = String(bs.maxConsecutiveTurns);
          if (![...turnSel.options].some(o => o.value === vStr)) turnSel.add(new Option(`${t('ui.integrate.aistudio_turns_label')}: ${vStr}`, vStr));
          turnSel.value = vStr;
        }
        if (typeof bs.turnDelayMs === 'number' && document.activeElement !== delaySel) {
          const dStr = String(bs.turnDelayMs);
          if (![...delaySel.options].some(o => o.value === dStr)) delaySel.add(new Option(`${t('ui.integrate.aistudio_delay_label')}: ${dStr}ms`, dStr));
          delaySel.value = dStr;
        }
        if (typeof bs.resultBudgetChars === 'number' && document.activeElement !== budgetSel) {
          const bStr = String(bs.resultBudgetChars);
          if (![...budgetSel.options].some(o => o.value === bStr)) budgetSel.add(new Option(`${t('ui.integrate.aistudio_budget_label')}: ${Math.round(bs.resultBudgetChars / 1000)}k`, bStr));
          budgetSel.value = bStr;
        }
        if (typeof bs.virtualCursor === 'boolean' && document.activeElement !== vcOpt.cb) vcOpt.cb.checked = bs.virtualCursor;
        if (typeof bs.autoSubmitSeed === 'boolean' && document.activeElement !== asOpt.cb) asOpt.cb.checked = bs.autoSubmitSeed;
        if (typeof bs.autoPilot === 'boolean' && document.activeElement !== apOpt.cb) apOpt.cb.checked = bs.autoPilot;
        if (typeof bs.autoMaxOutput === 'boolean' && document.activeElement !== autoMaxOpt.cb) autoMaxOpt.cb.checked = bs.autoMaxOutput;
        if (typeof bs.autoRetryErrors === 'boolean' && document.activeElement !== autoRetryOpt.cb) autoRetryOpt.cb.checked = bs.autoRetryErrors;
        if (typeof bs.autoWrapUpEnabled === 'boolean' && document.activeElement !== autoWrapOpt.cb) autoWrapOpt.cb.checked = bs.autoWrapUpEnabled;
      }
    };

    const paintStatus = (st) => {
      if (!st) return;
      syncBrowserSelect(st);
      renderBrowserDiag(st);
      renderAttachedTabs(st);
      pwrBox.hidden = !st.connected;
      if (st.connected) {
        const tel = st.telemetry || {};
        const used = Number(tel.totalTokens || 0);
        const win = Number(tel.contextWindow || 1048576) || 1048576;
        const pct = used > 0 ? Math.round((used / win) * 1000) / 10 : 0;
        pwrTel.textContent = used > 0
          ? `${used.toLocaleString()} / ${Math.round(win / 1000)}k (${pct}%)${tel.finishReason ? ' · ' + tel.finishReason : ''}`
          : t('ui.integrate.aistudio_tel_idle');
        pwrCtxTrack.hidden = used <= 0;
        if (used > 0) {
          pwrCtxFill.style.width = `${Math.min(100, pct)}%`;
          pwrCtxFill.className = 'aistudio-ctx-fill' + (pct >= 80 ? ' crit' : pct >= 60 ? ' warn' : '');
        }
        const workers = Array.isArray(st.swarmWorkers) ? st.swarmWorkers : [];
        bSwarmStop.hidden = workers.length === 0;
        swList.hidden = workers.length === 0;
        if (workers.length) swList.textContent = workers.map(w => `${w.role}${w.branch ? ' [' + w.branch + ']' : ''}`).join(' · ');
      }
      const det = Array.isArray(st.detectedBrowsers) ? st.detectedBrowsers : [];
      const uniqDetNames = [...new Set(det.map(b => b.browser || 'Browser'))];
      if (st.connected) {
        const baseTab = st.tabTitle || 'Google AI Studio';
        const extraTabs = (Number(st.attachedTabs) || 1) > 1 ? ' (+' + (Number(st.attachedTabs) - 1) + ')' : '';
        dState.className = 'aistudio-cdp-pill ready';
        dState.textContent = t('ui.integrate.aistudio_status_connected', {
          browser: st.browser || 'Browser',
          tab: baseTab + extraTabs,
          calls: String(st.totalCalls || 0),
        });
        bDisc.hidden = false;
      } else if (st.phase === 'reconnecting') {
        dState.className = 'aistudio-cdp-pill off';
        dState.textContent = t('ui.integrate.aistudio_status_reconnecting', { browser: st.browser || st.selectedBrowser || 'Browser' });
        bDisc.hidden = false;
      } else if (uniqDetNames.length) {
        dState.className = 'aistudio-cdp-pill ready';
        dState.textContent = t('ui.integrate.aistudio_status_ready', { browser: uniqDetNames.join(', ') });
        bDisc.hidden = true;
      } else {
        dState.className = 'aistudio-cdp-pill off';
        dState.textContent = t('ui.integrate.aistudio_status_idle');
        bDisc.hidden = true;
      }
      dErr.textContent = st.error || '';
      dErr.hidden = !st.error;
    };

    const refreshDirect = async () => {
      try { paintStatus(await api('aistudio/status')); }
      catch { dState.textContent = t('ui.integrate.aistudio_status_idle'); }
    };

    const savePrefsOnly = () => {
      api('action', {
        nom: 'aistudio-prefs',
        browser: bSel.value || 'auto',
        persistent: !!pCb.checked,
        autoApproveCdpPrompt: !!aaCb.checked,
        autoLinkBrowsers: currentAutoLink,
      }).catch(() => {});
    };
    bSel.addEventListener('change', savePrefsOnly);
    bRefWins.addEventListener('click', () => refreshDirect());
    pCb.addEventListener('change', savePrefsOnly);
    aaCb.addEventListener('change', savePrefsOnly);

    const runDirectAction = async (nom) => {
      bAttach.disabled = true; bLaunch.disabled = true; bDisc.disabled = true;
      dErr.hidden = true;
      try {
        const r = await api('action', {
          nom, browser: bSel.value || 'auto', persistent: !!pCb.checked, autoApproveCdpPrompt: !!aaCb.checked,
        });
        if (r && r.status) paintStatus(r.status);
        if (r && r.ok) {
          toast(nom === 'aistudio-disconnect' ? t('ui.integrate.aistudio_disconnected_toast') : t('ui.integrate.aistudio_connected_toast'));
        } else {
          const errMsg = (r && (r.error || r.message)) || 'Connection failed';
          dErr.textContent = errMsg; dErr.hidden = false; toast(errMsg, true);
        }
      } catch (e) {
        const errMsg = e && e.message ? e.message : String(e);
        dErr.textContent = errMsg; dErr.hidden = false; toast(errMsg, true);
      } finally {
        bAttach.disabled = false; bLaunch.disabled = false; bDisc.disabled = false;
      }
    };
    bAttach.addEventListener('click', () => runDirectAction('aistudio-connect'));
    bLaunch.addEventListener('click', () => runDirectAction('aistudio-launch'));
    bDisc.addEventListener('click', () => runDirectAction('aistudio-disconnect'));
    refreshDirect();

    // Collapsible 2: Alternative MV3 Extension
    const extDet = makeDetailsCard(t('ui.integrate.aistudio_ext_title'), false);
    const eHead = Object.assign(document.createElement('div'), { className: 'integrer-entete' });
    const eHint = Object.assign(document.createElement('p'), { className: 'aide doux', textContent: aiStudioHint });
    const eCopy = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.integrate.copy'), disabled: !aiStudioVal });
    const ePre = Object.assign(document.createElement('pre'), { className: 'integrer-pre', textContent: aiStudioVal || linkFallbackMsg });
    eCopy.addEventListener('click', () => { if (aiStudioVal) copyText(aiStudioVal, eCopy); });
    eHead.append(eHint, eCopy);
    extDet.body.append(eHead, ePre);

    wrap.append(directCard, pwrBox, presetDet.det, extDet.det);
    catBody.replaceChildren(wrap);
  };

  // ---- TAB 2: Modular Widgets (Fixed #theme bug + Essential controls first, Advanced in <details>) ----
  const renderWidgetsPane = () => {
    const st = integrerBuilderState;
    const baseOrigin = location.origin;
    const grid = Object.assign(document.createElement('div'), { className: 'integrer-builder-grid' });
    const left = Object.assign(document.createElement('div'), { className: 'integrer-controls' });
    const right = Object.assign(document.createElement('div'), { className: 'integrer-right-col' });

    const mkSelect = (labelTxt, opts, val, onChange) => {
      const wrap = Object.assign(document.createElement('label'), { className: 'integrer-field' });
      wrap.append(Object.assign(document.createElement('span'), { textContent: labelTxt }));
      const sel = document.createElement('select');
      for (const [v, l] of opts) sel.add(new Option(l, v, v === val, v === val));
      sel.addEventListener('change', () => { onChange(sel.value); refreshOutputs(); });
      wrap.append(sel);
      return wrap;
    };

    const modeSeg = Object.assign(document.createElement('div'), { className: 'seg-group', role: 'group' });
    const bSingle = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn seg-btn', textContent: t('ui.integrate.mode_single') });
    const bCompose = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn seg-btn', textContent: t('ui.integrate.mode_compose') });
    modeSeg.append(bSingle, bCompose);

    const singleSelWrap = mkSelect(
      t('ui.integrate.widget_label'),
      INTEGRER_WIDGET_DEFS.map(d => [d.id, t(d.key)]),
      st.widget,
      v => { st.widget = v; if (v === 'live-strip') st.size = 'banner'; }
    );

    const composeWrap = Object.assign(document.createElement('div'), { className: 'integrer-field' });
    composeWrap.append(Object.assign(document.createElement('span'), { textContent: t('ui.integrate.compose_hint') }));
    const checks = Object.assign(document.createElement('div'), { className: 'integrer-checks' });
    for (const id of INTEGRER_COMPOSABLE) {
      const def = INTEGRER_WIDGET_DEFS.find(d => d.id === id);
      const lbl = document.createElement('label');
      const cb = Object.assign(document.createElement('input'), { type: 'checkbox', checked: st.modules.includes(id) });
      cb.addEventListener('change', () => {
        if (cb.checked) { if (!st.modules.includes(id)) st.modules.push(id); }
        else st.modules = st.modules.filter(x => x !== id);
        if (!st.modules.length) { st.modules.push('kpis'); cb.checked = true; }
        refreshOutputs();
      });
      lbl.append(cb, document.createTextNode(def ? t(def.key) : id));
      checks.append(lbl);
    }
    composeWrap.append(checks);

    const projOpts = [['', t('ui.integrate.project_auto')]];
    for (const p of allProjects) projOpts.push([p.slug, `${p.name} (/${p.slug})`]);
    const projSel = mkSelect(t('ui.integrate.project_label'), projOpts, st.project, v => { st.project = v; });

    // Advanced embed options tucked into <details> (and fix #theme selector!)
    const advDet = makeDetailsCard(`${t('ui.integrate.theme_label')} · ${t('ui.integrate.chrome_label')} · ${t('ui.integrate.include_token')}`, false);
    const row1 = Object.assign(document.createElement('div'), { className: 'integrer-field-row' });
    row1.append(
      mkSelect(t('ui.integrate.chrome_label'), [
        ['none', t('ui.integrate.chrome_none')],
        ['minimal', t('ui.integrate.chrome_minimal')],
        ['full', t('ui.integrate.chrome_full')],
      ], st.chrome, v => { st.chrome = v; }),
      mkSelect(t('ui.integrate.bg_label'), [
        ['theme', t('ui.integrate.bg_theme')],
        ['transparent', t('ui.integrate.bg_transparent')],
      ], st.bg, v => { st.bg = v; }),
    );

    const themeOpts = [['', t('ui.integrate.theme_current')]];
    const themeSelEl = $('#theme') || $('#select-theme');
    if (themeSelEl) {
      for (const opt of [...themeSelEl.options]) themeOpts.push([opt.value, opt.textContent]);
    }
    const row2 = Object.assign(document.createElement('div'), { className: 'integrer-field-row' });
    row2.append(
      mkSelect(t('ui.integrate.theme_label'), themeOpts, st.theme, v => { st.theme = v; }),
      mkSelect(t('ui.integrate.density_label'), [
        ['', t('ui.integrate.density_auto')],
        ['compact', t('ui.integrate.density_compact')],
        ['comfort', t('ui.integrate.density_comfort')],
      ], st.density, v => { st.density = v; }),
    );

    const tokSel = mkSelect(t('ui.integrate.include_token'), [
      ['ro', t('ui.integrate.token_ro')],
      ['none', t('ui.integrate.token_none')],
      ['session', t('ui.integrate.token_session')],
    ], st.tokenMode, v => { st.tokenMode = v; });

    const groupField = Object.assign(document.createElement('label'), { className: 'integrer-field' });
    groupField.append(Object.assign(document.createElement('span'), { textContent: t('ui.integrate.group_label') }));
    const groupInput = Object.assign(document.createElement('input'), { type: 'text', value: st.group, placeholder: t('ui.integrate.group_ph') });
    groupInput.addEventListener('input', () => { st.group = groupInput.value.trim(); refreshOutputs(); });
    groupField.append(groupInput);

    const toggles = Object.assign(document.createElement('div'), { className: 'integrer-toggles-row' });
    const mkCb = (lbl, checked, onChange) => {
      const l = document.createElement('label');
      const cb = Object.assign(document.createElement('input'), { type: 'checkbox', checked });
      cb.addEventListener('change', () => { onChange(cb.checked); refreshOutputs(); });
      l.append(cb, document.createTextNode(lbl));
      return l;
    };
    toggles.append(
      mkCb(t('ui.integrate.readonly_label'), st.readonly, v => { st.readonly = v; }),
      mkCb(t('ui.integrate.autoresize_label'), st.autoResize, v => { st.autoResize = v; }),
    );
    advDet.body.append(row1, row2, tokSel, groupField, toggles);
    left.append(modeSeg, singleSelWrap, composeWrap, projSel, advDet.det);

    // Right column: Live preview + 4 code output tabs
    const previewBox = Object.assign(document.createElement('div'), { className: 'integrer-preview-box' });
    const previewBar = Object.assign(document.createElement('div'), { className: 'integrer-preview-bar' });
    const previewTitle = Object.assign(document.createElement('strong'), { textContent: t('ui.integrate.preview_title') });
    const previewActs = Object.assign(document.createElement('div'), { className: 'mini-actions' });
    const sizeSel = Object.assign(document.createElement('select'), { className: 'select-compact' });
    for (const [k, tk] of [
      ['card', 'ui.integrate.size_card'],
      ['sidebar', 'ui.integrate.size_sidebar'],
      ['portrait', 'ui.integrate.size_portrait'],
      ['wide', 'ui.integrate.size_wide'],
      ['banner', 'ui.integrate.size_banner'],
    ]) sizeSel.add(new Option(t(tk), k, k === st.size, k === st.size));
    const openFullA = Object.assign(document.createElement('a'), {
      className: 'mini-btn', target: '_blank', rel: 'noopener', textContent: '↗ ' + t('ui.integrate.open_preview'),
    });
    previewActs.append(sizeSel, openFullA);
    previewBar.append(previewTitle, previewActs);

    const previewStage = Object.assign(document.createElement('div'), { className: 'integrer-preview-stage' });
    const previewFrame = Object.assign(document.createElement('iframe'), { className: 'integrer-preview-frame', title: t('ui.integrate.preview_title') });
    previewFrame.setAttribute('allow', 'clipboard-write');
    previewStage.append(previewFrame);
    previewBox.append(previewBar, previewStage);

    const fmtTabs = Object.assign(document.createElement('div'), { className: 'integrer-tabs', role: 'tablist' });
    const codeCard = Object.assign(document.createElement('div'), { className: 'integrer-item' });
    const codeTop = Object.assign(document.createElement('div'), { className: 'integrer-entete' });
    const codeTitle = document.createElement('strong');
    const bCopyCode = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn principal', textContent: t('ui.integrate.copy') });
    const codePre = Object.assign(document.createElement('pre'), { className: 'integrer-pre' });
    codeTop.append(codeTitle, bCopyCode);
    codeCard.append(fmtTabs, codeTop, codePre);
    right.append(previewBox, codeCard);

    let fmtSections = [];
    const buildSnippetUrl = (forPreview = false) => {
      const p = new URLSearchParams();
      p.set('embed', '1');
      if (forPreview) { if (JETON) p.set('t', JETON); }
      else if (st.tokenMode === 'ro') p.set('t', snips.readOnlyToken || 'YOUR_READONLY_TOKEN');
      else if (st.tokenMode === 'session' && JETON) p.set('t', JETON);
      if (st.mode === 'compose') p.set('modules', st.modules.join(','));
      else p.set('widget', st.widget);
      if (st.project) p.set('project', st.project);
      if (st.chrome) p.set('chrome', st.chrome);
      if (st.bg === 'transparent') p.set('bg', 'transparent');
      if (st.theme) p.set('theme', st.theme);
      if (st.density) p.set('density', st.density);
      if (st.readonly) p.set('readonly', '1');
      if (st.group) p.set('group', st.group);
      return `${baseOrigin}/?${p.toString()}`;
    };

    const showFmt = idx => {
      integrerFmtTab = idx;
      const sec = fmtSections[idx];
      for (const [i, btn] of [...fmtTabs.children].entries()) btn.setAttribute('aria-selected', String(i === idx));
      if (sec) { codeTitle.textContent = sec.titre; codePre.textContent = sec.val; }
    };

    let lastPreviewUrl = '';
    const refreshOutputs = () => {
      const isCompose = st.mode === 'compose';
      bSingle.setAttribute('aria-pressed', String(!isCompose));
      bCompose.setAttribute('aria-pressed', String(isCompose));
      singleSelWrap.hidden = isCompose;
      composeWrap.hidden = !isCompose;

      const sz = INTEGRER_SIZE_PRESETS[st.size] || INTEGRER_SIZE_PRESETS.card;
      const pubUrl = buildSnippetUrl(false);
      const prevUrl = buildSnippetUrl(true);
      previewFrame.style.width = sz.w;
      previewFrame.style.height = sz.h;
      if (prevUrl !== lastPreviewUrl) { lastPreviewUrl = prevUrl; previewFrame.src = prevUrl; }
      openFullA.href = prevUrl;

      const tokVal = st.tokenMode === 'ro' ? (snips.readOnlyToken || 'YOUR_READONLY_TOKEN') : (st.tokenMode === 'session' ? JETON : '');
      const wcAttrs = [
        `src="${baseOrigin}"`,
        tokVal ? `token="${tokVal}"` : '',
        isCompose ? `modules="${st.modules.join(',')}"` : `widget="${st.widget}"`,
        st.project ? `project="${st.project}"` : '',
        st.chrome ? `chrome="${st.chrome}"` : '',
        st.bg === 'transparent' ? 'bg="transparent"' : '',
        st.theme ? `theme="${st.theme}"` : '',
        st.density ? `density="${st.density}"` : '',
        st.readonly ? 'readonly' : '',
        st.group ? `group="${st.group}"` : '',
        st.autoResize ? 'auto-resize' : '',
        `height="${sz.h}"`,
      ].filter(Boolean).join(' ');

      const jsOpts = {
        src: baseOrigin,
        ...(tokVal ? { token: tokVal } : {}),
        ...(isCompose ? { modules: st.modules.join(',') } : { widget: st.widget }),
        ...(st.project ? { project: st.project } : {}),
        chrome: st.chrome,
        ...(st.bg === 'transparent' ? { bg: 'transparent' } : {}),
        ...(st.theme ? { theme: st.theme } : {}),
        ...(st.density ? { density: st.density } : {}),
        ...(st.readonly ? { readonly: true } : {}),
        ...(st.group ? { group: st.group } : {}),
        ...(st.autoResize ? { autoResize: true } : {}),
        height: sz.h,
      };

      const iframeSnippet = `<iframe src="${pubUrl}" style="width:${sz.w};height:${sz.h};border:0;border-radius:12px${st.bg === 'transparent' ? ';background:transparent' : ''}" allow="clipboard-write"></iframe>`;
      const wcSnippet = `<script src="${baseOrigin}/embed.js" defer></script>\n<rebound-widget ${wcAttrs}></rebound-widget>`;
      const jsSnippet = `<div id="rebound-slot"></div>\n<script src="${baseOrigin}/embed.js"></script>\n<script>\n  const ctrl = ReboundEmbed.mount('#rebound-slot', ${JSON.stringify(jsOpts, null, 2)});\n</script>`;

      fmtSections = [
        { titre: t('ui.integrate.fmt_wc'), val: wcSnippet },
        { titre: t('ui.integrate.fmt_iframe'), val: iframeSnippet },
        { titre: t('ui.integrate.fmt_js'), val: jsSnippet },
        { titre: t('ui.integrate.fmt_url'), val: pubUrl },
      ];
      if (integrerFmtTab >= fmtSections.length) integrerFmtTab = 0;
      if (fmtTabs.children.length !== fmtSections.length) {
        fmtTabs.replaceChildren(...fmtSections.map((sec, idx) => {
          const b = Object.assign(document.createElement('button'), { type: 'button', role: 'tab', className: 'integrer-tab-btn', textContent: sec.titre });
          b.addEventListener('click', () => showFmt(idx));
          return b;
        }));
      }
      showFmt(integrerFmtTab);
    };

    bSingle.addEventListener('click', () => { st.mode = 'single'; refreshOutputs(); });
    bCompose.addEventListener('click', () => { st.mode = 'compose'; refreshOutputs(); });
    sizeSel.addEventListener('change', () => { st.size = sizeSel.value; refreshOutputs(); });
    bCopyCode.addEventListener('click', () => { const sec = fmtSections[integrerFmtTab]; if (sec) copyText(sec.val, bCopyCode); });

    grid.append(left, right);
    catBody.replaceChildren(grid);
    refreshOutputs();
  };

  // ---- TAB 3: Dashboards & Servers (Token + Collapsible Server Config + Focused Template Picker) ----
  const renderServersPane = () => {
    const wrap = Object.assign(document.createElement('div'), { className: 'integrer-stack' });
    const portNum = snips.uiConfiguredPort || snips.uiPort || 9490;
    const roTok = snips.readOnlyToken || 'YOUR_READONLY_TOKEN';
    const base = `http://127.0.0.1:${portNum}`;

    // 1. Read-only token manager
    const roBox = Object.assign(document.createElement('div'), { className: 'integrer-ro-box' });
    const roRow = Object.assign(document.createElement('div'), { className: 'integrer-ro-row' });
    const roTitle = Object.assign(document.createElement('strong'), { textContent: t('ui.integrate.ro_section') });
    const roActs = Object.assign(document.createElement('div'), { className: 'mini-actions' });
    const bGen = Object.assign(document.createElement('button'), {
      type: 'button', className: 'mini-btn principal',
      textContent: snips.hasReadOnlyToken ? t('ui.integrate.ro_rotate') : t('ui.integrate.ro_generate'),
    });
    const bCopyRo = Object.assign(document.createElement('button'), {
      type: 'button', className: 'mini-btn', textContent: t('ui.integrate.copy'), hidden: !snips.hasReadOnlyToken,
    });
    const bRevoke = Object.assign(document.createElement('button'), {
      type: 'button', className: 'mini-btn danger', textContent: t('ui.integrate.ro_revoke'), hidden: !snips.hasReadOnlyToken,
    });
    bGen.addEventListener('click', async () => {
      const r = await api('action', { nom: 'generer-jeton-lecture' }).catch(e => ({ ok: false, message: e.message }));
      toast(r.message || 'OK', !r.ok);
      if (r.ok) { snips.readOnlyToken = r.token; snips.hasReadOnlyToken = true; renderServersPane(); }
    });
    bCopyRo.addEventListener('click', () => copyText(snips.readOnlyToken || '', bCopyRo));
    bRevoke.addEventListener('click', async () => {
      const r = await api('action', { nom: 'revoquer-jeton-lecture' }).catch(e => ({ ok: false, message: e.message }));
      toast(r.message || 'OK', !r.ok);
      if (r.ok) { snips.readOnlyToken = ''; snips.hasReadOnlyToken = false; renderServersPane(); }
    });
    roActs.append(bGen, bCopyRo, bRevoke);
    roRow.append(roTitle, roActs);
    roBox.append(
      roRow,
      Object.assign(document.createElement('p'), { className: 'aide doux', textContent: t('ui.integrate.ro_desc') }),
      Object.assign(document.createElement('code'), { className: 'integrer-token-code', textContent: snips.hasReadOnlyToken ? snips.readOnlyToken : t('ui.integrate.ro_absent') })
    );

    // 2. Collapsible UI server / origins config
    const netDet = makeDetailsCard(t('ui.integrate.net_section'), false);
    const netGrid = Object.assign(document.createElement('div'), { className: 'integrer-net-grid' });
    const mkInp = (lbl, val, ph = '', ty = 'text') => {
      const w = Object.assign(document.createElement('label'), { className: 'integrer-field' });
      w.append(Object.assign(document.createElement('span'), { textContent: lbl }));
      const inp = Object.assign(document.createElement('input'), { type: ty, value: val || '', placeholder: ph });
      w.append(inp);
      return { wrap: w, inp };
    };
    const fPort = mkInp(t('ui.integrate.net_port'), String(snips.uiConfiguredPort || 0), '9490', 'number');
    const fHost = mkInp(t('ui.integrate.net_host'), snips.uiHost || '127.0.0.1', '127.0.0.1');
    const fEmbed = mkInp(t('ui.integrate.net_embed_origins'), snips.embedOrigins || '', 'https://dash.example.com');
    const fCors = mkInp(t('ui.integrate.net_cors_origins'), snips.corsOrigins || '', 'https://dash.example.com');
    const fHosts = mkInp(t('ui.integrate.net_allowed_hosts'), snips.allowedHosts || '', 'rebound.example.com');
    netGrid.append(fPort.wrap, fHost.wrap, fEmbed.wrap, fCors.wrap, fHosts.wrap);
    const bSaveNet = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn principal', textContent: t('ui.integrate.net_save') });
    const restartHint = Object.assign(document.createElement('small'), { className: 'doux', hidden: true, textContent: t('ui.integrate.net_restart_hint') });
    bSaveNet.addEventListener('click', async () => {
      const r = await api('action', {
        nom: 'sauver-embed-config',
        port: Number(fPort.inp.value || 0),
        host: fHost.inp.value.trim() || '127.0.0.1',
        embedOrigins: fEmbed.inp.value,
        corsOrigins: fCors.inp.value,
        allowedHosts: fHosts.inp.value,
      }).catch(e => ({ ok: false, message: e.message }));
      toast(r.message || 'OK', !r.ok);
      if (r.ok) {
        snips.uiConfiguredPort = Number(fPort.inp.value || 0);
        snips.uiHost = fHost.inp.value.trim() || '127.0.0.1';
        snips.embedOrigins = fEmbed.inp.value;
        snips.corsOrigins = fCors.inp.value;
        snips.allowedHosts = fHosts.inp.value;
        restartHint.hidden = !r.restartRequired;
      }
    });
    const netFoot = Object.assign(document.createElement('div'), { className: 'integrer-ro-row' });
    netFoot.append(bSaveNet, restartHint);
    netDet.body.append(netGrid, netFoot);

    // 3. Focused Template Picker (1 template at a time — no 10-card dump!)
    const templates = [
      {
        titre: t('ui.integrate.srv_api'),
        val: `# JSON summary (polling)\ncurl -H "Authorization: Bearer ${roTok}" "${base}/api/widgets/summary"\n\n# Live Server-Sent Events (SSE)\ncurl -N "${base}/api/events?t=${roTok}"\n\n# Headless fixed-port UI server\nrebound-mcp ui --no-browser --port ${portNum} --embed-origins "https://dash.example.com" --cors-origins "https://dash.example.com" --allowed-hosts "rebound.example.com"`,
      },
      {
        titre: t('ui.integrate.srv_homepage'),
        val: `# Homepage (services.yaml) - customapi widget\n- rebound-mcp:\n    icon: mdi-robot\n    href: ${base}/?embed=1&widget=studio&t=${roTok}\n    widget:\n      type: customapi\n      url: ${base}/api/widgets/summary\n      headers:\n        X-Token: ${roTok}\n      mappings:\n        - field: activeProjects\n          label: Projects\n        - field: activeAgents\n          label: Live Agents\n        - field: totalCalls\n          label: Calls`,
      },
      {
        titre: t('ui.integrate.srv_caddy'),
        val: `rebound.example.com {\n  reverse_proxy 127.0.0.1:${portNum} {\n    header_up Host {host}\n  }\n}\n# Add rebound.example.com to Allowed hosts above.`,
      },
      {
        titre: t('ui.integrate.srv_nginx'),
        val: `server {\n  listen 443 ssl;\n  server_name rebound.example.com;\n  location / {\n    proxy_pass http://127.0.0.1:${portNum};\n    proxy_set_header Host $host;\n    proxy_http_version 1.1;\n    proxy_set_header Connection "";\n    proxy_buffering off;\n  }\n}`,
      },
      {
        titre: t('ui.integrate.srv_tailscale'),
        val: `# Serve widgets privately on your tailnet (HTTPS, zero config)\ntailscale serve --bg ${portNum}\n# Add your *.ts.net hostname to Allowed hosts & Embed origins above.`,
      },
      {
        titre: t('ui.integrate.srv_systemd'),
        val: `# ~/.config/systemd/user/rebound-mcp-ui.service\n[Unit]\nDescription=rebound-mcp Modular UI & Widget Server\nAfter=network.target\n\n[Service]\nExecStart=%h/.local/bin/rebound-mcp ui --no-browser --port ${portNum}\nRestart=on-failure\n\n[Install]\nWantedBy=default.target\n# Enable: systemctl --user enable --now rebound-mcp-ui`,
      },
      {
        titre: t('ui.integrate.srv_launchd'),
        val: `<!-- ~/Library/LaunchAgents/com.reboundmcp.ui.plist -->\n<?xml version="1.0" encoding="UTF-8"?>\n<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n<plist version="1.0"><dict>\n  <key>Label</key><string>com.reboundmcp.ui</string>\n  <key>ProgramArguments</key><array>\n    <string>/usr/local/bin/rebound-mcp</string>\n    <string>ui</string><string>--no-browser</string><string>--port</string><string>${portNum}</string>\n  </array>\n  <key>RunAtLoad</key><true/>\n  <key>KeepAlive</key><true/>\n</dict></plist>`,
      },
      {
        titre: t('ui.integrate.srv_waybar'),
        val: `// ~/.config/waybar/config.jsonc\n"custom/rebound": {\n  "exec": "curl -sf -H 'X-Token: ${roTok}' '${base}/api/widgets/summary' | jq -c '{text: (\\"MCP \\" + (.activeProjects|tostring) + \\" (\\" + (.activeAgents|tostring) + \\")\\"), tooltip: (.projects|map(.name + \\": \\" + (if .active then \\"ON\\" else \\"OFF\\" end))|join(\\"\\\\n\\"))}'",\n  "return-type": "json",\n  "interval": 5\n}`,
      },
      {
        titre: t('ui.integrate.srv_swiftbar'),
        val: `#!/usr/bin/env bash\n# Save as rebound-mcp.5s.sh in your SwiftBar plugins folder (chmod +x)\nJSON=$(curl -sf -H "X-Token: ${roTok}" "${base}/api/widgets/summary" || echo '{}')\nACT=$(echo "$JSON" | jq -r '.activeProjects // 0')\nAG=$(echo "$JSON" | jq -r '.activeAgents // 0')\necho "MCP \${ACT} (\${AG})"\necho "---"\necho "Open Studio | href=${base}/?t=${roTok}"`,
      },
      {
        titre: t('ui.integrate.srv_agent_watcher'),
        val: `// ==UserScript==\n// @name         rebound-mcp Agent Site Blocker Watcher\n// @match        https://gemini.google.com/*\n// @match        https://claude.ai/*\n// @match        https://chatgpt.com/*\n// @grant        GM_notification\n// ==/UserScript==\n// Alerts you when the AI website asks for tool approval ("Allow" / "Autoriser") or hits a blocking error.\n(() => {\n  const RE_WAIT = /\\b(allow once|always allow|allow tool|autoriser|toujours autoriser|something went wrong|rate limit|try again|network error)\\b/i;\n  let lastSig = '';\n  const notify = (msg) => {\n    if (typeof GM_notification === 'function') { GM_notification({ title: 'rebound-mcp - Agent needs you', text: msg, timeout: 6000 }); return; }\n    if (typeof Notification !== 'undefined' && Notification.permission === 'granted') new Notification('rebound-mcp - Agent needs you', { body: msg });\n  };\n  if (typeof Notification !== 'undefined' && Notification.permission === 'default') Notification.requestPermission();\n  setInterval(() => {\n    const btns = [...document.querySelectorAll('button, [role="alert"], [role="dialog"]')];\n    const hit = btns.find(el => el.offsetParent && RE_WAIT.test((el.textContent || '').trim()));\n    const sig = hit ? (hit.textContent || '').trim().slice(0, 80) : '';\n    if (sig && sig !== lastSig) { lastSig = sig; notify(sig); }\n    if (!sig) lastSig = '';\n  }, 2500);\n})();`,
      },
    ];

    const tplCard = Object.assign(document.createElement('div'), { className: 'integrer-item' });
    const tplTabs = Object.assign(document.createElement('div'), { className: 'integrer-tabs', role: 'tablist' });
    const tplTop = Object.assign(document.createElement('div'), { className: 'integrer-entete' });
    const tplTitle = document.createElement('strong');
    const bCopyTpl = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn principal', textContent: t('ui.integrate.copy') });
    const tplPre = Object.assign(document.createElement('pre'), { className: 'integrer-pre' });
    tplTop.append(tplTitle, bCopyTpl);

    const showTpl = idx => {
      if (idx < 0 || idx >= templates.length) idx = 0;
      integrerSrvTab = idx;
      const tpl = templates[idx];
      for (const [i, btn] of [...tplTabs.children].entries()) btn.setAttribute('aria-selected', String(i === idx));
      tplTitle.textContent = tpl.titre;
      tplPre.textContent = tpl.val;
    };
    bCopyTpl.addEventListener('click', () => {
      const tpl = templates[integrerSrvTab];
      if (tpl) copyText(tpl.val, bCopyTpl);
    });
    tplTabs.replaceChildren(...templates.map((tpl, idx) => {
      const b = Object.assign(document.createElement('button'), { type: 'button', role: 'tab', className: 'integrer-tab-btn', textContent: tpl.titre });
      b.addEventListener('click', () => showTpl(idx));
      return b;
    }));
    tplCard.append(tplTabs, tplTop, tplPre);
    showTpl(integrerSrvTab);

    wrap.append(roBox, netDet.det, tplCard);
    catBody.replaceChildren(wrap);
  };

  const showCat = idx => {
    if (idx < 0 || idx >= catDefs.length) idx = 0;
    integrerCatActive = idx;
    for (const [i, b] of [...catRow.children].entries()) b.setAttribute('aria-selected', String(i === idx));
    if (idx === 0) renderMcpPane();
    else if (idx === 1) renderAiStudioPane();
    else if (idx === 2) renderWidgetsPane();
    else renderServersPane();
  };

  catRow.replaceChildren(...catDefs.map((lbl, idx) => {
    const b = Object.assign(document.createElement('button'), { type: 'button', role: 'tab', className: 'integrer-cat-btn', textContent: lbl });
    b.addEventListener('click', () => showCat(idx));
    return b;
  }));

  headBar.append(catRow);
  if (projSwitchWrap.childNodes.length) headBar.append(projSwitchWrap);
  cont.replaceChildren(headBar, catBody);
  showCat(integrerCatActive);
}
