// Lazy-loaded native ES module for the Integrate tab (zero bundler, served by Rust UI server).
let integrerCatActive = 0;
let integrerMcpTab = 0;
let integrerFmtTab = 0;
let integrerSrvTab = 0;
let integrerSelectedPort = 0;
let _lastCtxInstancePort = 0;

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
  { label: 'Grok', url: 'https://grok.com/connectors' },
  { label: 'Mistral Vibe', url: 'https://chat.mistral.ai' },
  { label: 'Perplexity', url: 'https://www.perplexity.ai' },
  { label: 'DeepSeek', url: 'https://chat.deepseek.com' },
  { label: 'Qwen', url: 'https://chat.qwen.ai' },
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

const WEB_AI_META = {
  'Claude.ai': { badge: 'C', color: '#d97757', subKey: 'ui.integrate.web_claude_sub', hasBridge: true },
  'ChatGPT': { badge: 'G', color: '#10a37f', subKey: 'ui.integrate.web_chatgpt_sub' },
  'Gemini Web': { badge: '✦', color: '#38bdf8', subKey: 'ui.integrate.web_gemini_sub', hasBridge: true },
  'Grok': { badge: 'X', color: '#a1a1aa', subKey: 'ui.integrate.web_grok_sub' },
  'Mistral Vibe': { badge: 'M', color: '#f59e0b', subKey: 'ui.integrate.web_mistral_sub' },
  'Perplexity': { badge: 'P', color: '#22d3ee', subKey: 'ui.integrate.web_perplexity_sub' },
  'DeepSeek': { badge: 'D', color: '#6366f1', subKey: 'ui.integrate.web_deepseek_sub', hasBridge: true },
  'Qwen': { badge: 'Q', color: '#a855f7', subKey: 'ui.integrate.web_qwen_sub', hasBridge: true },
};
function escHtmlAttr(val) {
  return String(val == null ? '' : val)
    .replace(/&/g, '&amp;')
    .replace(/"/g, '&quot;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;');
}
function classifyAttachedTab(url) {
  const u = String(url || '');
  if (/gemini\.google\.com/i.test(u)) return { cls: 'gemini', label: 'Gemini Web' };
  if (/claude\.ai/i.test(u)) return { cls: 'claude', label: 'Claude.ai' };
  if (/chat\.deepseek\.com/i.test(u)) return { cls: 'deepseek', label: 'DeepSeek' };
  if (/chat\.qwen\.ai/i.test(u)) return { cls: 'qwen', label: 'Qwen' };
  return { cls: 'aistudio', label: 'AI Studio' };
}
function makeStepHeader(num,title,desc=''){const head=Object.assign(document.createElement('div'),{className:'ais-step-head'});const badge=Object.assign(document.createElement('span'),{className:'ais-step-num',textContent:String(num),'aria-hidden':'true'});const txt=Object.assign(document.createElement('div'),{className:'ais-step-txt'});txt.append(Object.assign(document.createElement('strong'),{textContent:title}));if(desc)txt.append(Object.assign(document.createElement('p'),{className:'aide doux',textContent:desc}));head.append(badge,txt);return head;}
const MAX_TURNS_PRESETS=[[8,'8'],[15,'15'],[25,'25'],[50,'50'],[100,'100'],[0,'∞']];
function parseMaxTurnsValue(raw,fallback){const v=String(raw==null?'':raw).trim().toLowerCase();if(!v)return fallback;if(v==='∞'||v==='inf'||v==='infinity'||v==='unlimited'||v==='illimite'||v==='illimit\u00e9')return 0;if(!/^\d+$/.test(v))return null;const n=Number(v);return Number.isFinite(n)?Math.max(0,Math.min(5000,Math.round(n))):null;}

export async function rendrePanneauIntegrer(ctx) {
  const { $, api, t, toast, animerCopie, creerIconeProjet, nomDossier, JETON, instancePort, dernierMcp } = ctx;
  const confirmAction = typeof ctx.confirmerAction === 'function' ? ctx.confirmerAction : (_msg, fn) => fn();
  const cont = $('#integrer-blocs');
  if (!cont) return;
  const renderSeq = ++_integrerRenderSeq;

  const ctxPort = Number(instancePort || 0);
  if (ctxPort && ctxPort !== _lastCtxInstancePort) {
    _lastCtxInstancePort = ctxPort;
    integrerSelectedPort = ctxPort;
  }
  const targetPort = integrerSelectedPort || ctxPort || 0;
  let snips = null, lectureRatee = '';
  try { snips = await api('snippets' + (targetPort ? '?port=' + targetPort : '')); }
  catch (e) {
    lectureRatee = e.message || t('ui.err.request_failed');
    // The last known link stands in only for the project it belongs to; the network settings are never guessed.
    const connu = dernierMcp && (!targetPort || Number(dernierMcp.port) === Number(targetPort)) ? dernierMcp : {};
    const u = connu.lien || '';
    const s = connu.lienSse || '';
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
  const rafraichir = () => rendrePanneauIntegrer(ctx);

  // Unified header: 4 category tabs + live project switcher
  const headBar = Object.assign(document.createElement('div'), { className: 'integrer-head-bar' });
  const catRow = Object.assign(document.createElement('div'), { className: 'integrer-cat-tabs', role: 'tablist' });
  const catBody = Object.assign(document.createElement('div'), { className: 'integrer-body' });

  const activeProjDir = (snips && snips.folder) || ((dernierMcp && dernierMcp.enMarche && dernierMcp.dossier) ? dernierMcp.dossier : '');
  const allProjects = Array.isArray(snips.projects) ? snips.projects : [];
  const activeProjects = allProjects.filter(p => p && p.active && p.port);
  if (integrerSelectedPort && activeProjects.length > 0 && !activeProjects.some(p => Number(p.port) === Number(integrerSelectedPort))) {
    integrerSelectedPort = Number(activeProjects[0].port || 0);
    return rendrePanneauIntegrer(ctx);   // the answer above was about the stopped project
  }

  const projSwitchWrap = Object.assign(document.createElement('div'), { className: 'integrer-proj-switch' });
  if (activeProjects.length > 0) {
    const curPort = Number(integrerSelectedPort || targetPort || (dernierMcp && dernierMcp.port) || activeProjects[0].port || 0);
    const curProj = activeProjects.find(p => Number(p.port) === curPort) || activeProjects[0];
    const iconDir = (curProj && curProj.folder) || activeProjDir;
    if (iconDir) projSwitchWrap.append(creerIconeProjet(iconDir, 'integrer-proj-ico', 16));
    const pSel = Object.assign(document.createElement('select'), {
      className: 'select-compact',
      'aria-label': t('ui.integrate.project_label'),
    });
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

  // ---- TAB 0: MCP Clients (Guided 3-Step Flow) ----
  const renderMcpPane = () => {
    const wrap = Object.assign(document.createElement('div'), { className: 'integrer-stack ais-flow' });
    const linkFallbackMsg = (snips && snips.linkError) || t('ui.session.link_pending');
    const hasLink = Boolean(snips && snips.mcpUrl);
    const step1Mcp = Object.assign(document.createElement('section'), { className: 'ais-step' });
    step1Mcp.append(makeStepHeader(1, t('ui.integrate.mcp_hero_title'), hasLink ? t('ui.integrate.mcp_step1_sub') : linkFallbackMsg));
    const heroCard = Object.assign(document.createElement('div'), { className: 'integrer-item integrer-hero' });
    const heroTop = Object.assign(document.createElement('div'), { className: 'integrer-entete' });
    const heroLeft = Object.assign(document.createElement('div'), { className: 'ais-title-row' });
    heroLeft.append(Object.assign(document.createElement('span'), { className: 'ais-dot ' + (hasLink ? 'on' : 'idle') }), Object.assign(document.createElement('strong'), { textContent: t('ui.integrate.mcp_hero_title') }));
    heroTop.append(heroLeft);
    if (hasLink) {
      const bCopyUrl = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn principal', textContent: t('ui.integrate.copy') });
      bCopyUrl.addEventListener('click', () => copyText(snips.mcpUrl, bCopyUrl));
      heroTop.append(bCopyUrl);
    } else {
      const bGoProj = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn principal', textContent: t('ui.tab.projects') });
      bGoProj.addEventListener('click', () => { document.querySelector('[data-onglet="lancer"]')?.click(); });
      heroTop.append(bGoProj);
    }
    heroCard.append(heroTop, Object.assign(document.createElement('p'), { className: 'aide doux', textContent: hasLink ? t('ui.integrate.web_ai_hint') : linkFallbackMsg }));
    if (hasLink) heroCard.append(Object.assign(document.createElement('pre'), { className: 'integrer-pre integrer-pre-url', textContent: snips.mcpUrl }));
    step1Mcp.append(heroCard); wrap.append(step1Mcp);
    const webSection = Object.assign(document.createElement('section'), { className: 'ais-step' });
    webSection.append(makeStepHeader(2, t('ui.integrate.mcp_web_section'), t('ui.integrate.mcp_step2_sub')));
    const webGrid = Object.assign(document.createElement('div'), { className: 'integrer-web-grid' });
    for (const cli of WEB_AI_CLIENTS) {
      const m = WEB_AI_META[cli.label] || { badge: cli.label.slice(0, 1), color: '#60a5fa', subKey: '' };
      const card = Object.assign(document.createElement('div'), { className: 'integrer-web-card' });
      const badge = Object.assign(document.createElement('span'), { className: 'integrer-web-badge', textContent: m.badge });
      badge.style.setProperty('--cli-c', m.color);
      const meta = Object.assign(document.createElement('div'), { className: 'integrer-web-meta' });
      meta.append(Object.assign(document.createElement('strong'), { textContent: cli.label }), Object.assign(document.createElement('span'), { className: 'doux', textContent: m.subKey ? t(m.subKey) : '' }));
      const acts = Object.assign(document.createElement('div'), { className: 'integrer-web-acts' });
      if (m.hasBridge) {
        const bBridge = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn principal', textContent: t('ui.integrate.open_bridge_btn') });
        bBridge.addEventListener('click', () => showCat(1)); acts.append(bBridge);
      }
      const openA = Object.assign(document.createElement('a'), { className: 'mini-btn', href: cli.url, target: '_blank', rel: 'noopener', textContent: '↗', title: cli.label });
      if (hasLink) openA.addEventListener('click', () => { navigator.clipboard.writeText(snips.mcpUrl).then(() => toast(t('ui.session.connect_copied'))).catch(() => toast(t('ui.studio.copy_failed'), true)); });
      acts.append(openA); card.append(badge, meta, acts); webGrid.append(card);
    }
    webSection.append(webGrid); wrap.append(webSection);
    const clientSections = [
      { id: 'claude', titre: t('ui.integrate.tab_claude'), val: snips.claudeDesktop || '', aide: t('ui.integrate.claude_desktop_hint') },
      { id: 'claude_code', titre: t('ui.integrate.tab_claude_code'), val: snips.claudeCodeCli || '', aide: t('ui.integrate.claude_code_hint') },
      { id: 'vscode', titre: t('ui.integrate.tab_vscode'), val: snips.vscode || '', aide: '' },
      { id: 'codex', titre: t('ui.integrate.tab_codex'), val: snips.codexToml || '', aide: t('ui.integrate.codex_hint') },
      { id: 'gemini_cli', titre: t('ui.integrate.tab_gemini_cli'), val: snips.geminiCli || '', aide: t('ui.integrate.gemini_cli_hint') },
      { id: 'sse', titre: t('ui.integrate.tab_sse'), val: snips.sseUrl || '', aide: '' },
    ];
    const step3Mcp = Object.assign(document.createElement('section'), { className: 'ais-step' });
    step3Mcp.append(makeStepHeader(3, t('ui.integrate.mcp_desktop_section'), t('ui.integrate.mcp_step3_sub')));
    const cliCard = Object.assign(document.createElement('div'), { className: 'integrer-item' });
    const cliTabs = Object.assign(document.createElement('div'), { className: 'integrer-tabs', role: 'tablist' });
    const cliHead = Object.assign(document.createElement('div'), { className: 'integrer-entete' });
    const cliTitle = document.createElement('strong');
    const bCopyCli = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn principal', textContent: t('ui.integrate.copy') });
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
    bCopyCli.addEventListener('click', () => { const sec = clientSections[integrerMcpTab]; if (sec && sec.val) copyText(sec.val, bCopyCli); });
    cliTabs.replaceChildren(...clientSections.map((sec, idx) => {
      const b = Object.assign(document.createElement('button'), { type: 'button', role: 'tab', className: 'integrer-tab-btn', textContent: sec.titre });
      b.addEventListener('click', () => showClient(idx));
      return b;
    }));
    cliCard.append(cliTabs, cliHead, cliHint, cliPre);
    step3Mcp.append(cliCard);
    wrap.append(step3Mcp);
    showClient(integrerMcpTab);
    catBody.replaceChildren(wrap);
  };

  // ---- TAB 1: Google AI Studio & Gemini Web (Guided 4-Step Ergonomic Layout) ----
  const renderAiStudioPane = () => {
    const linkFallbackMsg = (snips && snips.linkError) || t('ui.session.link_pending');
    const aiStudioHint = t('ui.integrate.aistudio_hint', { dir: (snips && snips.aiStudioExtDir) || 'extensions/aistudio-bridge' });
    const aiStudioFirefoxHint = t('ui.integrate.ais_firefox_hint', { file: (snips && snips.aiStudioFirefoxPackage) || 'rebound-mcp-firefox.xpi' });
    const userscriptBasePath = (snips && snips.userscriptPath) || '/api/userscript/rebound-mcp-bridge.user.js';
    const userscriptInstallUrl = `${location.origin}${userscriptBasePath}${JETON ? `?t=${encodeURIComponent(JETON)}` : ''}`;
    const userscriptDownloadUrl = `${location.origin}${userscriptBasePath}?download=1${JETON ? `&t=${encodeURIComponent(JETON)}` : ''}`;
    const aiStudioVal = (snips && (snips.aiStudioBundle || snips.localMcpUrl || snips.mcpUrl)) || '';
    const AIS_ORIGIN = 'https://' + 'aistudio.google.com';
    const GEM_ORIGIN = 'https://' + 'gemini.google.com';
    const wrap = Object.assign(document.createElement('div'), { className: 'integrer-stack ais-flow' });
    let lastStatus = null;
    // Every action answers: a refused or lost one is said, and the controls go back to what is really saved.
    // Settings leave one at a time, in the order of the clicks; until the last one is answered, the controls keep what the user chose.
    let reglagesDemandes = 0, reglagesFinis = 0, fileReglages = Promise.resolve();
    const agir = async corps => {
      const demander = () => api('action', corps).catch(e => ({ ok: false, error: e.message }));
      const reglage = corps.nom === 'aistudio-prefs';
      if (reglage) { reglagesDemandes++; fileReglages = fileReglages.then(demander); }
      const r = await (reglage ? fileReglages : demander());
      if (reglage) reglagesFinis++;
      const rate = !r || r.ok === false;
      paintStatus((r && r.status) || (rate ? lastStatus : null), rate);
      if (!rate) return r;
      const msg = (r && (r.error || r.message)) || t('ui.err.request_failed');
      dErr.textContent = msg; dErr.hidden = false;
      toast(msg, true);
      return null;
    };

    // STEP 1: Browser Status & Connection
    const step1 = Object.assign(document.createElement('section'), { className: 'ais-step' });
    step1.dataset.aisStep = '1';
    step1.append(makeStepHeader(1, t('ui.integrate.ais_step1_title'), t('ui.integrate.ais_step1_desc')));
    const heroCard = Object.assign(document.createElement('div'), { className: 'integrer-item ais-hero-card' });
    const heroMain = Object.assign(document.createElement('div'), { className: 'ais-hero-main' });
    const heroInfo = Object.assign(document.createElement('div'), { className: 'ais-hero-info' });
    const heroTitleRow = Object.assign(document.createElement('div'), { className: 'ais-title-row' });
    const heroDot = Object.assign(document.createElement('span'), { className: 'ais-dot idle' });
    const heroTitle = Object.assign(document.createElement('strong'), { className: 'ais-hero-title', textContent: t('ui.integrate.ais_hero_title') });
    const dState = Object.assign(document.createElement('span'), { className: 'aistudio-cdp-pill off', textContent: t('ui.integrate.aistudio_status_idle') });
    heroTitleRow.append(heroDot, heroTitle, dState);
    const heroSub = Object.assign(document.createElement('p'), { className: 'aide doux', textContent: t('ui.integrate.ais_hero_sub_idle') });
    heroInfo.append(heroTitleRow, heroSub);
    const heroActs = Object.assign(document.createElement('div'), { className: 'ais-hero-acts' });
    const bSel = Object.assign(document.createElement('select'), { className: 'input-compact', 'aria-label': t('ui.integrate.aistudio_browser_label') });
    bSel.add(new Option(t('ui.integrate.aistudio_browser_auto'), 'auto'));
    const bRefWins = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: '↻', title: t('ui.integrate.aistudio_refresh_btn') });
    const bOpenExt = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn principal', textContent: t('ui.integrate.ais_open_ext_btn'), title: t('ui.integrate.ais_open_ext_title') });
    const bOpenFirefoxExt = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.integrate.ais_open_firefox_btn'), title: t('ui.integrate.ais_open_firefox_title') });
    const bInstallUserscript = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.integrate.ais_tampermonkey_btn'), title: t('ui.integrate.ais_tampermonkey_title') });
    const bAttach = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.integrate.ais_connect_btn') });
    const bLaunch = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.integrate.aistudio_launch_btn') });
    const bDisc = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn danger', hidden: true, textContent: t('ui.integrate.aistudio_disconnect_btn') });
    bOpenExt.addEventListener('click', async () => {
      if (await agir({ nom: 'aistudio-open-ext-dir' })) toast(t('ui.integrate.ais_open_ext_ok'));
    });
    bOpenFirefoxExt.addEventListener('click', async () => {
      if (await agir({ nom: 'aistudio-open-firefox-ext-dir' })) toast(t('ui.integrate.ais_open_firefox_ok'));
    });
    bInstallUserscript.addEventListener('click', () => {
      window.open(userscriptInstallUrl, '_blank', 'noopener');
      toast(t('ui.integrate.ais_tampermonkey_opened'));
    });
    heroActs.append(bOpenExt, bOpenFirefoxExt, bInstallUserscript, bSel, bRefWins, bAttach, bLaunch, bDisc);
    heroMain.append(heroInfo, heroActs);
    const dWins = Object.assign(document.createElement('div'), { className: 'ais-attached-strip', hidden: true });
    const dErr = Object.assign(document.createElement('p'), { className: 'aide ais-err', hidden: true });
    const browsersBlock = Object.assign(document.createElement('div'), { className: 'ais-browsers-inline' });
    browsersBlock.append(Object.assign(document.createElement('div'), { className: 'integrer-sec-lbl', textContent: t('ui.integrate.ais_browsers_sub') }));
    const dDiag = Object.assign(document.createElement('div'), { className: 'ais-browsers-body' });
    browsersBlock.append(dDiag);
    heroCard.append(heroMain, dWins, dErr, browsersBlock);
    step1.append(heroCard);

    // STEP 2: Choose Your Surface
    const step2 = Object.assign(document.createElement('section'), { className: 'ais-step' });
    step2.dataset.aisStep = '2';
    step2.append(makeStepHeader(2, t('ui.integrate.ais_step2_title'), t('ui.integrate.ais_step2_desc')));
    const launchGrid = Object.assign(document.createElement('div'), { className: 'ais-launch-grid' });
    const mkLaunchCard = (cls, badgeTxt, titleKey, descKey, ptsKey, ctaKey, surfName, fallbackUrl) => {
      const card = Object.assign(document.createElement('div'), { className: 'ais-launch-card ' + cls });
      const top = Object.assign(document.createElement('div'), { className: 'ais-launch-top' });
      top.append(Object.assign(document.createElement('span'), { className: 'ais-launch-badge', textContent: badgeTxt }), Object.assign(document.createElement('strong'), { textContent: t(titleKey) }));
      const desc = Object.assign(document.createElement('p'), { className: 'aide doux', textContent: t(descKey) });
      const ptsList = Object.assign(document.createElement('ul'), { className: 'ais-surface-pts' });
      for (const pt of String(t(ptsKey) || '').split('|').map(s => s.trim()).filter(Boolean)) ptsList.append(Object.assign(document.createElement('li'), { textContent: pt }));
      const btn = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn ' + (cls === 'aistudio' ? 'principal' : ''), textContent: t(ctaKey) + ' ↗' });
      btn.addEventListener('click', async () => {
        if (lastStatus && lastStatus.connected && surfName) {
          btn.disabled = true;
          if (await agir({ nom: 'aistudio-open-surface', surface: surfName })) toast(t('ui.integrate.aistudio_surface_opened'));
          btn.disabled = false;
        } else { window.open(fallbackUrl, '_blank', 'noopener'); }
      });
      card.append(top, desc, ptsList, btn);
      return card;
    };
    launchGrid.append(
      mkLaunchCard('aistudio', '✦ AI Studio', 'ui.integrate.ais_card_aistudio_title', 'ui.integrate.ais_card_aistudio_desc', 'ui.integrate.ais_card_aistudio_pts', 'ui.integrate.ais_card_aistudio_cta', 'chat', AIS_ORIGIN + '/prompts/new_chat'),
      mkLaunchCard('gemini', '◈ Gemini', 'ui.integrate.ais_card_gemini_title', 'ui.integrate.ais_card_gemini_desc', 'ui.integrate.ais_card_gemini_pts', 'ui.integrate.ais_card_gemini_cta', 'gemini', GEM_ORIGIN + '/app')
    );
    step2.append(launchGrid);

    // STEP 3: Essential Autopilot & Editable Max Turns
    const step3 = Object.assign(document.createElement('section'), { className: 'ais-step' });
    step3.dataset.aisStep = '3';
    step3.append(makeStepHeader(3, t('ui.integrate.ais_step3_title'), t('ui.integrate.ais_step3_desc')));
    const pilotCard = Object.assign(document.createElement('div'), { className: 'integrer-item ais-card ais-pilot-card' });
    const pilotHead = Object.assign(document.createElement('div'), { className: 'integrer-entete' });
    pilotHead.append(Object.assign(document.createElement('div'), { className: 'integrer-sec-lbl', textContent: t('ui.integrate.ais_pilot_title') }));
    const pwrTel = Object.assign(document.createElement('span'), { className: 'doux ais-tel-pill', textContent: '' });
    pilotHead.append(pwrTel);
    const pwrCtxTrack = Object.assign(document.createElement('div'), { className: 'aistudio-ctx-track', hidden: true });
    const pwrCtxFill = Object.assign(document.createElement('span'), { className: 'aistudio-ctx-fill' });
    pwrCtxTrack.append(pwrCtxFill);

    let currentMode = 'full_auto';
    const modeDefs = [
      { id: 'full_auto', label: t('ui.integrate.aistudio_mode_full'), sub: t('ui.integrate.ais_mode_full_sub') },
      { id: 'read_auto', label: t('ui.integrate.ais_mode_read'), sub: t('ui.integrate.ais_mode_read_sub') },
      { id: 'manual', label: t('ui.integrate.aistudio_mode_manual'), sub: t('ui.integrate.ais_mode_manual_sub') },
    ];
    const modeGrid = Object.assign(document.createElement('div'), { className: 'ais-mode-grid', role: 'group', 'aria-label': t('ui.integrate.aistudio_mode_label') });
    const modeBtns = new Map();
    const setModeUi = (m) => {
      currentMode = m || 'full_auto';
      for (const [id, b] of modeBtns.entries()) b.setAttribute('aria-pressed', String(id === currentMode));
    };
    for (const md of modeDefs) {
      const b = Object.assign(document.createElement('button'), { type: 'button', className: 'ais-mode-card' });
      b.append(Object.assign(document.createElement('strong'), { textContent: md.label }), Object.assign(document.createElement('span'), { className: 'doux', textContent: md.sub }));
      b.addEventListener('click', () => { setModeUi(md.id); saveBridgePresets(); });
      modeBtns.set(md.id, b);
      modeGrid.append(b);
    }
    setModeUi('full_auto');

    let currentTurns = 25;
    const turnsBox = Object.assign(document.createElement('div'), { className: 'ais-turns-box' });
    const turnsTop = Object.assign(document.createElement('div'), { className: 'ais-turns-top' });
    const turnsMeta = Object.assign(document.createElement('div'), { className: 'ais-turns-meta' });
    turnsMeta.append(Object.assign(document.createElement('strong'), { textContent: t('ui.integrate.ais_turns_title') }), Object.assign(document.createElement('span'), { className: 'doux', textContent: t('ui.integrate.ais_turns_hint') }));
    const turnsInput = Object.assign(document.createElement('input'), { type: 'text', inputMode: 'numeric', className: 'ais-turns-input', value: '25', title: t('ui.integrate.ais_turns_hint'), 'aria-label': t('ui.integrate.ais_turns_input_aria') });
    turnsInput.dataset.role = 'max-turns-input';
    turnsTop.append(turnsMeta, turnsInput);
    const turnsPresetsRow = Object.assign(document.createElement('div'), { className: 'ais-turns-presets seg-group', role: 'group', 'aria-label': t('ui.integrate.ais_turns_title') });
    const turnBtns = new Map();
    const formatTurnsDisplay = (val) => (Number(val) === 0 ? '∞' : String(Number(val)));
    const setTurnsUi = (val, forceInput = false) => {
      const clamped = Math.max(0, Math.min(5000, Math.round(Number(val) || 0)));
      currentTurns = clamped;
      if (forceInput || document.activeElement !== turnsInput) turnsInput.value = formatTurnsDisplay(clamped);
      turnsInput.dataset.value = String(clamped);
      for (const [v, b] of turnBtns.entries()) b.setAttribute('aria-pressed', String(v === clamped));
    };
    const commitTurnsInput = () => {
      const parsed = parseMaxTurnsValue(turnsInput.value, currentTurns);
      if (parsed === null) { turnsInput.value = formatTurnsDisplay(currentTurns); return; }
      const changed = parsed !== currentTurns;
      setTurnsUi(parsed, true);
      if (changed) saveBridgePresets();
    };
    turnsInput.addEventListener('focus', () => { if (turnsInput.value === '∞') turnsInput.value = '0'; turnsInput.select(); });
    turnsInput.addEventListener('keydown', (ev) => {
      if (ev.key === 'Enter') { ev.preventDefault(); commitTurnsInput(); turnsInput.blur(); }
      else if (ev.key === 'Escape') { ev.preventDefault(); turnsInput.value = formatTurnsDisplay(currentTurns); turnsInput.blur(); }
    });
    turnsInput.addEventListener('blur', () => { commitTurnsInput(); });
    for (const [val, lbl] of MAX_TURNS_PRESETS) {
      const b = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn seg-btn ais-turns-preset-btn', textContent: lbl });
      b.dataset.turnsPreset = String(val);
      b.addEventListener('click', () => { setTurnsUi(val, true); saveBridgePresets(); });
      turnBtns.set(val, b);
      turnsPresetsRow.append(b);
    }
    setTurnsUi(25, true);
    turnsBox.append(turnsTop, turnsPresetsRow);

    const mkSw = (key, titleKey, defVal) => {
      const lbl = Object.assign(document.createElement('label'), { className: 'ais-sw-chip', title: t(titleKey) });
      const cb = Object.assign(document.createElement('input'), { type: 'checkbox', checked: defVal });
      lbl.append(cb, Object.assign(document.createElement('span'), { textContent: t(key) }));
      return { lbl, cb };
    };
    const vcOpt = mkSw('ui.integrate.ais_sw_vcursor', 'ui.integrate.aistudio_vcursor_label', true);
    const apOpt = mkSw('ui.integrate.ais_sw_autopilot', 'ui.integrate.aistudio_autopilot_label', true);
    const autoRetryOpt = mkSw('ui.integrate.ais_sw_autoretry', 'ui.integrate.aistudio_autoretry_label', true);
    const autoWrapOpt = mkSw('ui.integrate.ais_sw_autowrap', 'ui.integrate.aistudio_autowrap_label', true);
    const swGrid = Object.assign(document.createElement('div'), { className: 'ais-sw-grid' });
    swGrid.append(vcOpt.lbl, apOpt.lbl, autoRetryOpt.lbl, autoWrapOpt.lbl);
    pilotCard.append(pilotHead, pwrCtxTrack, modeGrid, turnsBox, swGrid);
    step3.append(pilotCard);

    // STEP 4: Advanced Tools (All collapsed)
    const step4 = Object.assign(document.createElement('section'), { className: 'ais-step' });
    step4.dataset.aisStep = '4';
    step4.append(makeStepHeader(4, t('ui.integrate.ais_step4_title'), t('ui.integrate.ais_step4_desc')));
    const advStack = Object.assign(document.createElement('div'), { className: 'ais-adv-stack' });

    const surfDet = makeDetailsCard(t('ui.integrate.ais_adv_surfaces_sum'), false);
    const surfBtnsRow = Object.assign(document.createElement('div'), { className: 'ais-surf-chips' });
    const mkSurfBtn = (surf, key, fallbackUrl) => {
      const b = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t(key) });
      b.addEventListener('click', async () => {
        if (lastStatus && lastStatus.connected) {
          b.disabled = true;
          if (await agir({ nom: 'aistudio-open-surface', surface: surf })) toast(t('ui.integrate.aistudio_surface_opened'));
          b.disabled = false;
        } else { window.open(fallbackUrl, '_blank', 'noopener'); }
      });
      return b;
    };
    surfBtnsRow.append(
      mkSurfBtn('compare', 'ui.integrate.aistudio_open_compare', AIS_ORIGIN + '/prompts/new_chat'),
      mkSurfBtn('build', 'ui.integrate.aistudio_open_build', AIS_ORIGIN + '/apps'),
      mkSurfBtn('live', 'ui.integrate.aistudio_open_live', AIS_ORIGIN + '/live'),
      mkSurfBtn('speech', 'ui.integrate.aistudio_open_speech', AIS_ORIGIN + '/generate-speech'),
      mkSurfBtn('agents', 'ui.integrate.aistudio_open_agents', AIS_ORIGIN + '/agent-dashboard'),
      mkSurfBtn('claude', 'ui.integrate.aistudio_open_claude', 'https://claude.ai/new'),
      mkSurfBtn('deepseek', 'ui.integrate.aistudio_open_deepseek', 'https://chat.deepseek.com/'),
      mkSurfBtn('qwen', 'ui.integrate.aistudio_open_qwen', 'https://chat.qwen.ai/')
    );
    surfDet.body.append(surfBtnsRow);

    const advDet = makeDetailsCard(t('ui.integrate.ais_adv_tuning_sum'), false);
    const delaySel = Object.assign(document.createElement('select'), { className: 'input-compact', 'aria-label': t('ui.integrate.aistudio_delay_label') });
    for (const ms of [0, 120, 400, 1000]) delaySel.add(new Option(t('ui.integrate.aistudio_delay_label') + ': ' + ms + 'ms', String(ms)));
    const budgetSel = Object.assign(document.createElement('select'), { className: 'input-compact', 'aria-label': t('ui.integrate.aistudio_budget_label') });
    for (const [val, lbl] of [['120000', '120k'], ['220000', '220k'], ['400000', '400k'], ['650000', '650k']]) budgetSel.add(new Option(t('ui.integrate.aistudio_budget_label') + ': ' + lbl, val));
    const advRow1 = Object.assign(document.createElement('div'), { className: 'integrer-ro-row' });
    advRow1.append(delaySel, budgetSel);
    const mkAdvCb = (key, defVal) => {
      const lbl = Object.assign(document.createElement('label'), { className: 'perm-auto-lbl' });
      const cb = Object.assign(document.createElement('input'), { type: 'checkbox', checked: defVal });
      lbl.append(cb, Object.assign(document.createElement('span'), { textContent: t(key) }));
      return { lbl, cb };
    };
    const pOpt = mkAdvCb('ui.integrate.aistudio_persistent_label', false);
    const aaOpt = mkAdvCb('ui.integrate.aistudio_auto_approve_label', false);
    const hbOpt = mkAdvCb('ui.integrate.aistudio_hide_banner_label', false);
    const asOpt = mkAdvCb('ui.integrate.aistudio_autosubmit_label', true);
    const autoMaxOpt = mkAdvCb('ui.integrate.aistudio_automax_label', true);
    const pCb = pOpt.cb;
    const aaCb = aaOpt.cb;
    const hbCb = hbOpt.cb;
    const advRow2 = Object.assign(document.createElement('div'), { className: 'ais-adv-checks' });
    advRow2.append(pOpt.lbl, aaOpt.lbl, hbOpt.lbl, asOpt.lbl, autoMaxOpt.lbl);
    advDet.body.append(advRow1, advRow2);

    const swarmDet = makeDetailsCard(t('ui.integrate.ais_swarm_title'), false);
    const swTa = Object.assign(document.createElement('textarea'), { className: 'aistudio-swarm-ta', rows: 2, placeholder: t('ui.integrate.aistudio_swarm_ph') });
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
    bSwarmGo.addEventListener('click', async () => {
      const tasks = swTa.value.split(/\r?\n/).map(s => s.trim()).filter(Boolean);
      if (!tasks.length) { toast(t('ui.integrate.aistudio_swarm_empty'), true); return; }
      bSwarmGo.disabled = true;
      // The full path: two projects may share a folder name.
      const r = await agir({ nom: 'aistudio-swarm-spawn', project: activeProjDir || '', tasks, useWorktrees: !!swWtCb.checked, openCompare: !!swCmpCb.checked });
      if (r) toast(t('ui.integrate.aistudio_swarm_ok', { count: String((r.result && r.result.count) || tasks.length) }));
      bSwarmGo.disabled = false;
    });
    bSwarmStop.addEventListener('click', () => {
      confirmAction(t('ui.confirm.aistudio_swarm_stop'), async () => {
        bSwarmStop.disabled = true;
        if (await agir({ nom: 'aistudio-swarm-stop' })) toast(t('ui.integrate.aistudio_swarm_stopped'));
        bSwarmStop.disabled = false;
      });
    });

    const saveBridgePresets = async () => {
      if (await agir({ nom: 'aistudio-prefs', bridgeSettings: { mode: currentMode || 'full_auto', maxConsecutiveTurns: Number(currentTurns), turnDelayMs: Number(delaySel.value), resultBudgetChars: Number(budgetSel.value), virtualCursor: !!vcOpt.cb.checked, autoSubmitSeed: !!asOpt.cb.checked, autoPilot: !!apOpt.cb.checked, autoMaxOutput: !!autoMaxOpt.cb.checked, autoRetryErrors: !!autoRetryOpt.cb.checked, autoWrapUpEnabled: !!autoWrapOpt.cb.checked, hideRemoteDebuggingBanner: !!hbCb.checked } })) toast(t('ui.integrate.aistudio_presets_saved'));
    };
    for (const el of [delaySel, budgetSel, vcOpt.cb, asOpt.cb, apOpt.cb, autoMaxOpt.cb, autoRetryOpt.cb, autoWrapOpt.cb, hbCb]) el.addEventListener('change', saveBridgePresets);

    const inspectUrlForBrowser = (fam) => fam === 'brave' ? 'brave://inspect/#remote-debugging' : fam === 'edge' ? 'edge://inspect/#remote-debugging' : fam === 'vivaldi' ? 'vivaldi://inspect/#remote-debugging' : 'chrome://inspect/#remote-debugging';
    const normalizeBrowserFamily = (name) => {
      const low = String(name || '').trim().toLowerCase();
      if (!low) return '';
      if (low.includes('librewolf')) return 'librewolf';
      if (low.includes('waterfox')) return 'waterfox';
      if (low.includes('firefox') || low.includes('gecko')) return 'firefox';
      if (low === 'zen' || low.includes('zen ')) return 'zen';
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
        rows.push({ name: b.name || fam, fam, ready: Boolean(liveHit), source: liveHit ? String(liveHit.source || '') : '', port: (connHit && connHit.cdpPort) || (liveHit ? liveHit.port : 0), connected: Boolean(connHit && connHit.connected), connTabs: connHit ? Number(connHit.attachedTabs || 0) : 0, connKey: connHit ? connHit.key : '', inspectUrl: inspectUrlForBrowser(fam) });
      }
      for (const d of det) {
        const fam = normalizeBrowserFamily(d.browser);
        if (fam && seenFam.has(fam)) continue;
        if (fam) seenFam.add(fam);
        const connHit = conns.find(c => normalizeBrowserFamily(c.family || c.browser) === fam && (c.connected || c.running));
        rows.push({ name: d.browser || 'Browser', fam: fam || 'chrome', ready: true, source: String(d.source || ''), port: d.port || 0, connected: Boolean(connHit && connHit.connected), connTabs: connHit ? Number(connHit.attachedTabs || 0) : 0, connKey: connHit ? connHit.key : '', inspectUrl: inspectUrlForBrowser(fam || 'chrome') });
      }
      dDiag.replaceChildren();
      if (!rows.length) { dDiag.append(Object.assign(document.createElement('p'), { className: 'aide doux aistudio-win-note', textContent: t('ui.integrate.aistudio_diag_none') })); return; }
      let hasInactive = false;
      let needsAutoApproveHint = false;
      for (const row of rows) {
        if (autoLinkSet.has(row.fam) && row.ready && !row.connected && row.source === 'DevToolsActivePort' && !st.autoApproveCdpPrompt) {
          needsAutoApproveHint = true;
        }
        const line = Object.assign(document.createElement('div'), { className: 'ais-browser-row' });
        const left = Object.assign(document.createElement('div'), { className: 'aistudio-win-info' });
        left.append(Object.assign(document.createElement('span'), { className: 'ais-dot ' + (row.connected ? 'on' : row.ready ? 'ready' : 'idle') }), Object.assign(document.createElement('strong'), { className: 'aistudio-win-title', textContent: row.name }), Object.assign(document.createElement('span'), { className: 'aistudio-cdp-pill ' + (row.connected || row.ready ? 'ready' : 'off'), textContent: row.connected ? t('ui.integrate.aistudio_browser_linked', { tabs: String(row.connTabs) }) : row.ready ? t('ui.integrate.aistudio_cdp_ready') : t('ui.integrate.aistudio_cdp_off') }));
        const right = Object.assign(document.createElement('div'), { className: 'ais-browser-acts' });
        const alLbl = Object.assign(document.createElement('label'), { className: 'ais-auto-pill', title: t('ui.integrate.aistudio_autolink_tip', { browser: row.name }) });
        const alCb = Object.assign(document.createElement('input'), { type: 'checkbox', checked: autoLinkSet.has(row.fam) });
        alCb.addEventListener('change', async () => {
          const next = new Set(currentAutoLink);
          if (alCb.checked) next.add(row.fam); else next.delete(row.fam);
          currentAutoLink = [...next];
          const relier = alCb.checked && row.ready && !row.connected;
          if (await agir({ nom: 'aistudio-prefs', browser: bSel.value || 'auto', persistent: !!pCb.checked, autoApproveCdpPrompt: !!aaCb.checked, autoLinkBrowsers: currentAutoLink }) && relier) {
            await agir({ nom: 'aistudio-connect', browser: row.fam, autoOpen: false, persistent: true, autoApproveCdpPrompt: !!aaCb.checked });
          }
        });
        alLbl.append(alCb, Object.assign(document.createElement('span'), { textContent: t('ui.integrate.ais_browser_auto_short') }));
        right.append(alLbl);
        if (row.connected) {
          const bDiscOne = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.integrate.aistudio_disconnect_one') });
          bDiscOne.addEventListener('click', () => {
            confirmAction(t('ui.confirm.aistudio_disconnect', { target: row.name }), async () => {
              bDiscOne.disabled = true;
              await agir({ nom: 'aistudio-disconnect', browser: row.connKey || row.fam });
              bDiscOne.disabled = false;
            });
          });
          right.append(bDiscOne);
        } else if (row.ready) {
          const bConnOne = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn principal', textContent: t('ui.integrate.aistudio_connect_one') });
          bConnOne.addEventListener('click', async () => {
            bConnOne.disabled = true;
            await agir({ nom: 'aistudio-connect', browser: row.fam, autoOpen: false, persistent: !!pCb.checked || autoLinkSet.has(row.fam), autoApproveCdpPrompt: !!aaCb.checked });
            bConnOne.disabled = false;
          });
          right.append(bConnOne);
        } else {
          hasInactive = true;
          const bCopyUrl = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.integrate.ais_browser_activate'), title: row.inspectUrl });
          bCopyUrl.addEventListener('click', () => copyText(row.inspectUrl, bCopyUrl));
          right.append(bCopyUrl);
        }
        line.append(left, right); dDiag.append(line);
      }
      if (needsAutoApproveHint) dDiag.append(Object.assign(document.createElement('p'), { className: 'aide doux aistudio-win-note', textContent: t('ui.integrate.ais_autolink_needs_autoapprove') }));
      if (hasInactive) dDiag.append(Object.assign(document.createElement('p'), { className: 'aide doux aistudio-win-note', textContent: t('ui.integrate.ais_browser_activate_hint') }));
    };

    const renderAttachedTabs = (st) => {
      const tabs = Array.isArray(st.attachedTabList) ? st.attachedTabList : [];
      if (!st.connected) { dWins.hidden = true; dWins.replaceChildren(); return; }
      dWins.hidden = false; dWins.replaceChildren();
      if (!tabs.length) { dWins.append(Object.assign(document.createElement('p'), { className: 'aide doux aistudio-win-note', textContent: t('ui.integrate.aistudio_no_tabs_hint') })); return; }
      const list = Object.assign(document.createElement('div'), { className: 'aistudio-tab-chips' });
      for (const tab of tabs) {
        const surf = classifyAttachedTab(tab.url);
        const chip = Object.assign(document.createElement('span'), { className: 'aistudio-tab-chip' });
        chip.append(Object.assign(document.createElement('span'), { className: 'aistudio-win-prof ' + surf.cls, textContent: (tab.browser ? tab.browser + ' · ' : '') + surf.label }), Object.assign(document.createElement('span'), { className: 'aistudio-win-title', textContent: tab.title || surf.label }));
        list.append(chip);
      }
      dWins.append(list);
    };

    // `force` also repaints the control that has the focus: after a failed save it shows a value nobody kept.
    const syncBrowserSelect = (st, force = false) => {
      const libre = el => force || document.activeElement !== el;
      const installed = Array.isArray(st.installedBrowsers) ? st.installedBrowsers : [];
      const det = Array.isArray(st.detectedBrowsers) ? st.detectedBrowsers : [];
      const wanted = st.selectedBrowser || bSel.value || 'auto';
      const seenIds = new Set(['auto']); const seenFamilies = new Set();
      const opts = [{ v: 'auto', l: t('ui.integrate.aistudio_browser_auto') }];
      const readyLbl = t('ui.integrate.aistudio_cdp_ready');
      for (const b of installed) {
        const id = String(b.id || '').toLowerCase(); const fam = normalizeBrowserFamily(id || b.name);
        if (!id || seenIds.has(id) || (fam && seenFamilies.has(fam))) continue;
        seenIds.add(id); if (fam) seenFamilies.add(fam);
        const liveHit = det.find(d => normalizeBrowserFamily(d.browser) === fam);
        opts.push({ v: id, l: liveHit ? b.name + ' (' + readyLbl + ')' : b.name });
      }
      for (const d of det) {
        const fam = normalizeBrowserFamily(d.browser);
        if (fam && seenFamilies.has(fam)) continue;
        const val = 'port:' + d.port; if (seenIds.has(val)) continue;
        seenIds.add(val); if (fam) seenFamilies.add(fam);
        opts.push({ v: val, l: (d.browser || 'Browser') + ' (' + readyLbl + ')' });
      }
      const sig = opts.map(o => o.v + ':' + o.l).join('|');
      if (bSel.dataset.sig !== sig) { bSel.dataset.sig = sig; bSel.replaceChildren(...opts.map(o => new Option(o.l, o.v))); }
      if ([...bSel.options].some(o => o.value === wanted)) bSel.value = wanted;
      if (typeof st.persistent === 'boolean' && libre(pCb)) pCb.checked = st.persistent;
      if (typeof st.autoApproveCdpPrompt === 'boolean' && libre(aaCb)) aaCb.checked = st.autoApproveCdpPrompt;
      if (typeof st.hideRemoteDebuggingBanner === 'boolean' && libre(hbCb)) hbCb.checked = st.hideRemoteDebuggingBanner;
      const bs = st.bridgeSettings;
      if (bs && typeof bs === 'object') {
        if (bs.mode) setModeUi(bs.mode);
        if (typeof bs.maxConsecutiveTurns === 'number') setTurnsUi(bs.maxConsecutiveTurns, force);
        if (typeof bs.turnDelayMs === 'number' && libre(delaySel)) { const dStr = String(bs.turnDelayMs); if (![...delaySel.options].some(o => o.value === dStr)) delaySel.add(new Option(t('ui.integrate.aistudio_delay_label') + ': ' + dStr + 'ms', dStr)); delaySel.value = dStr; }
        if (typeof bs.resultBudgetChars === 'number' && libre(budgetSel)) { const bStr = String(bs.resultBudgetChars); if (![...budgetSel.options].some(o => o.value === bStr)) budgetSel.add(new Option(t('ui.integrate.aistudio_budget_label') + ': ' + Math.round(bs.resultBudgetChars / 1000) + 'k', bStr)); budgetSel.value = bStr; }
        if (typeof bs.virtualCursor === 'boolean' && libre(vcOpt.cb)) vcOpt.cb.checked = bs.virtualCursor;
        if (typeof bs.autoSubmitSeed === 'boolean' && libre(asOpt.cb)) asOpt.cb.checked = bs.autoSubmitSeed;
        if (typeof bs.autoPilot === 'boolean' && libre(apOpt.cb)) apOpt.cb.checked = bs.autoPilot;
        if (typeof bs.autoMaxOutput === 'boolean' && libre(autoMaxOpt.cb)) autoMaxOpt.cb.checked = bs.autoMaxOutput;
        if (typeof bs.autoRetryErrors === 'boolean' && libre(autoRetryOpt.cb)) autoRetryOpt.cb.checked = bs.autoRetryErrors;
        if (typeof bs.autoWrapUpEnabled === 'boolean' && libre(autoWrapOpt.cb)) autoWrapOpt.cb.checked = bs.autoWrapUpEnabled;
        if (typeof bs.hideRemoteDebuggingBanner === 'boolean' && libre(hbCb)) hbCb.checked = bs.hideRemoteDebuggingBanner;
      }
    };

    // Before the first status the controls show defaults, not the saved settings: touching one would save them all.
    const reglagesPont = [bSel, pCb, aaCb, hbCb, delaySel, budgetSel, turnsInput, ...modeBtns.values(), ...turnBtns.values(), ...[vcOpt, asOpt, apOpt, autoMaxOpt, autoRetryOpt, autoWrapOpt].map(o => o.cb)];
    for (const el of reglagesPont) el.disabled = true;

    const paintStatus = (st, force = false) => {
      if (!st) return;
      lastStatus = st;
      for (const el of reglagesPont) el.disabled = false;
      if (reglagesDemandes === reglagesFinis) { syncBrowserSelect(st, force); renderBrowserDiag(st); }
      renderAttachedTabs(st);
      if (st.connected) {
        const tel = st.telemetry || {};
        const used = Number(tel.totalTokens || 0);
        const win = Number(tel.contextWindow || 1048576) || 1048576;
        const pct = used > 0 ? Math.round((used / win) * 1000) / 10 : 0;
        pwrTel.textContent = used > 0 ? used.toLocaleString() + ' / ' + Math.round(win / 1000) + 'k (' + pct + '%)' + (tel.finishReason ? ' · ' + tel.finishReason : '') : '';
        pwrCtxTrack.hidden = used <= 0;
        if (used > 0) { pwrCtxFill.style.width = Math.min(100, pct) + '%'; pwrCtxFill.className = 'aistudio-ctx-fill' + (pct >= 80 ? ' crit' : pct >= 60 ? ' warn' : ''); }
        const workers = Array.isArray(st.swarmWorkers) ? st.swarmWorkers : [];
        bSwarmStop.hidden = workers.length === 0; swList.hidden = workers.length === 0;
        if (workers.length) swList.textContent = workers.map(w => w.role + (w.branch ? ' [' + w.branch + ']' : '')).join(' · ');
      } else { pwrTel.textContent = ''; pwrCtxTrack.hidden = true; bSwarmStop.hidden = true; swList.hidden = true; }
      const det = Array.isArray(st.detectedBrowsers) ? st.detectedBrowsers : [];
      const uniqDetNames = [...new Set(det.map(b => b.browser || 'Browser'))];
      const extList = Array.isArray(st.extensionClients) ? st.extensionClients : [];
      if (st.connected) {
        const isExt = st.transport === 'extension' || (extList.length > 0 && !st.cdpPort);
        heroDot.className = 'ais-dot on'; dState.className = 'aistudio-cdp-pill ready';
        dState.textContent = isExt
          ? t('ui.integrate.ais_ext_live_badge', { tabs: String(Number(st.attachedTabs) || 0) })
          : t('ui.integrate.aistudio_browser_linked', { tabs: String(Number(st.attachedTabs) || 0) });
        heroSub.textContent = isExt
          ? t('ui.integrate.ais_hero_sub_ext', { browser: st.browser || 'Browser', tabs: String(Number(st.attachedTabs) || 0) })
          : t('ui.integrate.ais_hero_sub_conn', { browser: st.browser || 'Browser', tabs: String(Number(st.attachedTabs) || 0), calls: String(st.totalCalls || 0) });
        bAttach.hidden = true; bDisc.hidden = false;
      } else if (st.phase === 'reconnecting') {
        heroDot.className = 'ais-dot ready'; dState.className = 'aistudio-cdp-pill off';
        dState.textContent = t('ui.integrate.aistudio_status_reconnecting', { browser: st.browser || st.selectedBrowser || 'Browser' });
        heroSub.textContent = t('ui.integrate.ais_hero_sub_idle'); bAttach.hidden = false; bDisc.hidden = false;
      } else if (uniqDetNames.length) {
        heroDot.className = 'ais-dot ready'; dState.className = 'aistudio-cdp-pill ready';
        dState.textContent = t('ui.integrate.aistudio_status_ready', { browser: uniqDetNames.join(', ') });
        heroSub.textContent = t('ui.integrate.ais_hero_sub_ready', { browser: uniqDetNames[0] }); bAttach.hidden = false; bDisc.hidden = true;
      } else {
        heroDot.className = 'ais-dot idle'; dState.className = 'aistudio-cdp-pill off';
        dState.textContent = t('ui.integrate.aistudio_status_idle'); heroSub.textContent = t('ui.integrate.ais_hero_sub_idle'); bAttach.hidden = false; bDisc.hidden = true;
      }
      dErr.textContent = st.error || ''; dErr.hidden = !st.error;
    };
    const refreshDirect = async () => {
      try {
        const vu = reglagesDemandes, st = await api('aistudio/status');
        if (vu === reglagesDemandes) paintStatus(st);   // otherwise the answer to that change paints a newer one
      }
      catch (e) { dState.textContent = t('ui.integrate.aistudio_status_idle'); dErr.textContent = e.message; dErr.hidden = false; }
    };
    const savePrefsOnly = () => agir({ nom: 'aistudio-prefs', browser: bSel.value || 'auto', persistent: !!pCb.checked, autoApproveCdpPrompt: !!aaCb.checked, autoLinkBrowsers: currentAutoLink });
    bSel.addEventListener('change', savePrefsOnly); bRefWins.addEventListener('click', () => refreshDirect()); pCb.addEventListener('change', savePrefsOnly); aaCb.addEventListener('change', savePrefsOnly);
    const runDirectAction = async (nom, browserOverride = null) => {
      bAttach.disabled = true; bLaunch.disabled = true; bDisc.disabled = true; dErr.hidden = true;
      const browserArg = browserOverride !== null ? browserOverride : (bSel.value || 'auto');
      const r = await agir({ nom, browser: browserArg, autoOpen: false, persistent: !!pCb.checked, autoApproveCdpPrompt: !!aaCb.checked });
      if (r) toast(nom === 'aistudio-disconnect' ? t('ui.integrate.aistudio_disconnected_toast') : t('ui.integrate.aistudio_connected_toast'));
      bAttach.disabled = false; bLaunch.disabled = false; bDisc.disabled = false;
    };
    bAttach.addEventListener('click', () => runDirectAction('aistudio-connect'));
    bLaunch.addEventListener('click', () => runDirectAction('aistudio-launch'));
    bDisc.addEventListener('click', () => {
      const selVal = bSel.value || 'auto';
      const discTarget = selVal === 'auto' ? 'all' : selVal;
      const selLabel = (bSel.selectedOptions && bSel.selectedOptions[0] && bSel.selectedOptions[0].textContent) || discTarget;
      confirmAction(t('ui.confirm.aistudio_disconnect', { target: selLabel }), () => runDirectAction('aistudio-disconnect', discTarget));
    });
    refreshDirect();

    const extDet = makeDetailsCard(t('ui.integrate.aistudio_ext_title'), false);
    const eHead = Object.assign(document.createElement('div'), { className: 'integrer-entete' });
    const eHint = Object.assign(document.createElement('p'), { className: 'aide doux', textContent: aiStudioHint });
    const eCopy = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.integrate.copy'), disabled: !aiStudioVal });
    const ePre = Object.assign(document.createElement('pre'), { className: 'integrer-pre', textContent: aiStudioVal || linkFallbackMsg });
    eCopy.addEventListener('click', () => { if (aiStudioVal) copyText(aiStudioVal, eCopy); });
    eHead.append(eHint, eCopy);
    const ffHead = Object.assign(document.createElement('div'), { className: 'integrer-entete' });
    const ffHint = Object.assign(document.createElement('p'), { className: 'aide doux', textContent: aiStudioFirefoxHint });
    const ffBtn = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.integrate.ais_open_firefox_btn') });
    ffBtn.addEventListener('click', async () => {
      if (await agir({ nom: 'aistudio-open-firefox-ext-dir' })) toast(t('ui.integrate.ais_open_firefox_ok'));
    });
    const ffDl = Object.assign(document.createElement('a'), {
      className: 'mini-btn principal',
      href: `${location.origin}${(snips && snips.firefoxPackagePath) || '/api/extension/rebound-mcp-firefox.xpi'}${JETON ? `?t=${encodeURIComponent(JETON)}` : ''}`,
      download: 'rebound-mcp-firefox.xpi',
      textContent: t('ui.integrate.ais_firefox_download'),
    });
    const ffActs = Object.assign(document.createElement('div'), { className: 'ais-browser-acts' });
    ffActs.append(ffDl, ffBtn);
    ffHead.append(ffHint, ffActs);
    const tmHead = Object.assign(document.createElement('div'), { className: 'integrer-entete' });
    const tmHint = Object.assign(document.createElement('p'), { className: 'aide doux', textContent: t('ui.integrate.ais_tampermonkey_hint') });
    const tmActs = Object.assign(document.createElement('div'), { className: 'ais-browser-acts' });
    const tmInstall = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn principal', textContent: t('ui.integrate.ais_tampermonkey_install') });
    tmInstall.addEventListener('click', () => {
      window.open(userscriptInstallUrl, '_blank', 'noopener');
      toast(t('ui.integrate.ais_tampermonkey_opened'));
    });
    const tmDl = Object.assign(document.createElement('a'), {
      className: 'mini-btn',
      href: userscriptDownloadUrl,
      download: 'rebound-mcp-bridge.user.js',
      textContent: t('ui.integrate.ais_tampermonkey_download'),
    });
    const tmCopy = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.integrate.ais_tampermonkey_copy') });
    tmCopy.addEventListener('click', async () => {
      tmCopy.disabled = true;
      try {
        const r = await fetch(userscriptBasePath, { headers: JETON ? { 'X-Token': JETON } : {} });
        if (!r.ok) throw new Error('HTTP ' + r.status);
        const code = await r.text();
        await copyText(code, tmCopy);
      } catch (e) {
        toast((e && e.message) || t('ui.studio.copy_failed'), true);
      } finally {
        tmCopy.disabled = false;
      }
    });
    tmActs.append(tmInstall, tmDl, tmCopy);
    tmHead.append(tmHint, tmActs);
    extDet.body.append(eHead, ffHead, tmHead, ePre);

    advStack.append(surfDet.det, advDet.det, swarmDet.det, extDet.det);
    step4.append(advStack);
    wrap.append(step1, step2, step3, step4);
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

    if (!lectureRatee && !allProjects.some(p => p.slug === st.project)) st.project = '';   // removed since it was chosen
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
      if (sizeSel.value !== st.size) sizeSel.value = st.size;
      const pubUrl = buildSnippetUrl(false);
      const prevUrl = buildSnippetUrl(true);
      previewFrame.style.width = sz.w;
      previewFrame.style.height = sz.h;
      if (prevUrl !== lastPreviewUrl) { lastPreviewUrl = prevUrl; previewFrame.src = prevUrl; }
      openFullA.href = prevUrl;

      const tokVal = st.tokenMode === 'ro' ? (snips.readOnlyToken || 'YOUR_READONLY_TOKEN') : (st.tokenMode === 'session' ? JETON : '');
      const wcAttrs = [
        `src="${escHtmlAttr(baseOrigin)}"`,
        tokVal ? `token="${escHtmlAttr(tokVal)}"` : '',
        isCompose ? `modules="${escHtmlAttr(st.modules.join(','))}"` : `widget="${escHtmlAttr(st.widget)}"`,
        st.project ? `project="${escHtmlAttr(st.project)}"` : '',
        st.chrome ? `chrome="${escHtmlAttr(st.chrome)}"` : '',
        st.bg === 'transparent' ? 'bg="transparent"' : '',
        st.theme ? `theme="${escHtmlAttr(st.theme)}"` : '',
        st.density ? `density="${escHtmlAttr(st.density)}"` : '',
        st.readonly ? 'readonly' : '',
        st.group ? `group="${escHtmlAttr(st.group)}"` : '',
        st.autoResize ? 'auto-resize' : '',
        `height="${escHtmlAttr(sz.h)}"`,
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

      const iframeSnippet = `<iframe src="${escHtmlAttr(pubUrl)}" style="width:${sz.w};height:${sz.h};border:0;border-radius:12px${st.bg === 'transparent' ? ';background:transparent' : ''}" allow="clipboard-write"></iframe>`;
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
  let serversNetOpen = false;
  let serversRestartRequired = false;
  const renderServersPane = () => {
    if (lectureRatee) { catBody.replaceChildren(); return; }   // nothing read: nothing to save, generate or revoke
    const wrap = Object.assign(document.createElement('div'), { className: 'integrer-stack' });
    const portNum = snips.uiConfiguredPort || snips.uiPort || 9490;
    const roTok = snips.readOnlyToken || 'YOUR_READONLY_TOKEN';
    const rawHost = String(snips.uiHost || '127.0.0.1').trim();
    const effHost = (!rawHost || rawHost === '0.0.0.0' || rawHost === '::') ? '127.0.0.1' : rawHost;
    const hostFmt = effHost.includes(':') && !effHost.startsWith('[') ? `[${effHost}]` : effHost;
    const base = `http://${hostFmt}:${portNum}`;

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
    bGen.addEventListener('click', () => {
      const execGen = async () => {
        const r = await api('action', { nom: 'generer-jeton-lecture' }).catch(e => ({ ok: false, message: e.message }));
        toast(r.message || 'OK', !r.ok);
        if (r.ok) { snips.readOnlyToken = r.token; snips.hasReadOnlyToken = true; renderServersPane(); }
      };
      if (snips.hasReadOnlyToken) {
        confirmAction(t('ui.confirm.ro_rotate'), execGen);
        return;
      }
      execGen();
    });
    bCopyRo.addEventListener('click', () => copyText(snips.readOnlyToken || '', bCopyRo));
    bRevoke.addEventListener('click', () => {
      confirmAction(t('ui.confirm.ro_revoke'), async () => {
        const r = await api('action', { nom: 'revoquer-jeton-lecture' }).catch(e => ({ ok: false, message: e.message }));
        toast(r.message || 'OK', !r.ok);
        if (r.ok) { snips.readOnlyToken = ''; snips.hasReadOnlyToken = false; renderServersPane(); }
      });
    });
    roActs.append(bGen, bCopyRo, bRevoke);
    roRow.append(roTitle, roActs);
    roBox.append(
      roRow,
      Object.assign(document.createElement('p'), { className: 'aide doux', textContent: t('ui.integrate.ro_desc') }),
      Object.assign(document.createElement('code'), { className: 'integrer-token-code', textContent: snips.hasReadOnlyToken ? snips.readOnlyToken : t('ui.integrate.ro_absent') })
    );

    // 2. Collapsible UI server / origins config
    const netDet = makeDetailsCard(t('ui.integrate.net_section'), serversNetOpen);
    netDet.det.addEventListener('toggle', () => { serversNetOpen = netDet.det.open; });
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
    const restartHint = Object.assign(document.createElement('small'), { className: 'doux', hidden: !serversRestartRequired, textContent: t('ui.integrate.net_restart_hint') });
    bSaveNet.addEventListener('click', async () => {
      const parsedPort = Number(fPort.inp.value === '' ? 0 : fPort.inp.value);
      // Only what was changed: the other fields may show values given on the command line for this run.
      const corps = { nom: 'sauver-embed-config' };
      if (parsedPort !== Number(snips.uiConfiguredPort || 0)) corps.port = Number.isFinite(parsedPort) ? parsedPort : -1;
      const hote = fHost.inp.value.trim() || '127.0.0.1';
      if (hote !== (snips.uiHost || '127.0.0.1')) corps.host = hote;
      for (const [cle, champ] of [['embedOrigins', fEmbed], ['corsOrigins', fCors], ['allowedHosts', fHosts]]) {
        if (champ.inp.value !== String(snips[cle] || "")) corps[cle] = champ.inp.value;
      }
      const r = await api('action', corps).catch(e => ({ ok: false, message: e.message }));
      toast(r.message || 'OK', !r.ok);
      if (r.ok) {
        snips.uiConfiguredPort = Number(fPort.inp.value || 0);
        snips.uiHost = fHost.inp.value.trim() || '127.0.0.1';
        snips.embedOrigins = fEmbed.inp.value;
        snips.corsOrigins = fCors.inp.value;
        snips.allowedHosts = fHosts.inp.value;
        serversRestartRequired = Boolean(r.restartRequired);
        serversNetOpen = true;
        renderServersPane();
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
        val: `// ==UserScript==\n// @name         rebound-mcp Agent Site Blocker Watcher\n// @match        https://gemini.google.com/*\n// @match        https://aistudio.google.com/*\n// @match        https://claude.ai/*\n// @match        https://chatgpt.com/*\n// @match        https://chat.deepseek.com/*\n// @match        https://chat.qwen.ai/*\n// @grant        GM_notification\n// ==/UserScript==\n// Alerts you when the AI website asks for tool approval ("Allow" / "Autoriser") or hits a blocking error.\n(() => {\n  const RE_WAIT = /\\b(allow once|always allow|allow tool|autoriser|toujours autoriser|something went wrong|rate limit|try again|network error)\\b/i;\n  let lastSig = '';\n  const notify = (msg) => {\n    if (typeof GM_notification === 'function') { GM_notification({ title: 'rebound-mcp - Agent needs you', text: msg, timeout: 6000 }); return; }\n    if (typeof Notification !== 'undefined' && Notification.permission === 'granted') new Notification('rebound-mcp - Agent needs you', { body: msg });\n  };\n  if (typeof Notification !== 'undefined' && Notification.permission === 'default') Notification.requestPermission();\n  setInterval(() => {\n    const btns = [...document.querySelectorAll('button, [role="alert"], [role="dialog"]')];\n    const hit = btns.find(el => el.offsetParent && RE_WAIT.test((el.textContent || '').trim()));\n    const sig = hit ? (hit.textContent || '').trim().slice(0, 80) : '';\n    if (sig && sig !== lastSig) { lastSig = sig; notify(sig); }\n    if (!sig) lastSig = '';\n  }, 2500);\n})();`,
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
  if (lectureRatee) {
    const bRelire = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.integrate.retry') });
    bRelire.addEventListener('click', rafraichir);
    const avis = Object.assign(document.createElement('p'), { className: 'alerte integrer-echec', textContent: t('ui.integrate.load_failed', { err: lectureRatee }) + ' ' });
    avis.append(bRelire);
    headBar.after(avis);
  }
  showCat(integrerCatActive);
}

