// rebound-mcp web page: display only. Everything goes through the local server API. Styling is in themes.css.
const params = new URLSearchParams(location.search);
const JETON = params.get('t') || sessionStorage.getItem('jeton') || '';
sessionStorage.setItem('jeton', JETON);
const EMBED_MODE = params.get('embed') === '1' || params.get('embed') === 'true' || params.has('widget') || params.has('modules');
const NATIVE_MODE = params.get('native') === '1';
const URL_TAB = params.get('tab') || '';
const URL_WIDGET = (params.get('widget') || '').trim().toLowerCase();
const URL_MODULES = (params.get('modules') || '').split(',').map(s => s.trim().toLowerCase()).filter(Boolean);
const URL_PROJECT = (params.get('project') || '').trim();
const URL_CHROME = (params.get('chrome') || (URL_WIDGET || URL_MODULES.length ? 'none' : '')).trim().toLowerCase();
const URL_BG = (params.get('bg') || '').trim().toLowerCase();
const URL_ACCENT = (params.get('accent') || '').trim();
const URL_RADIUS = (params.get('radius') || '').trim();
const URL_PADDING = (params.get('padding') || '').trim();
const URL_READONLY = params.get('readonly') === '1' || params.get('readonly') === 'true';
const URL_PANES = (params.get('panes') || '').trim().toLowerCase();
const URL_LAYOUT = (params.get('layout') || '').trim().toLowerCase();
const URL_POLL_MS = Math.max(0, Math.min(30000, Number(params.get('poll') || '0') || 0));
const URL_GROUP = (params.get('group') || '').trim();
const URL_THEME = params.get('theme') || '';
const URL_LANG = params.get('lang') || '';
const URL_DENSITY = params.get('density') || '';
const URL_INSTANCE = Number(params.get('instance') || '0');
const IS_MAC = typeof navigator !== 'undefined' && /mac|iphone|ipad|ipod/i.test(navigator.platform || navigator.userAgent || '');
if (params.has('t')) {
  params.delete('t');
  const qs = params.toString();
  history.replaceState(null, '', location.pathname + (qs ? '?' + qs : '') + location.hash);   // keep token out of the address bar
}
if (EMBED_MODE) document.body.classList.add('mode-embed');
if (URL_CHROME === 'none') document.body.classList.add('embed-chrome-none');
else if (URL_CHROME === 'minimal') document.body.classList.add('embed-chrome-minimal');
if (URL_BG === 'transparent') document.body.classList.add('embed-bg-transparent');
if (URL_READONLY) document.body.classList.add('embed-readonly');
if (/^#[0-9a-f]{3,8}$/i.test(URL_ACCENT)) {
  document.documentElement.style.setProperty('--champ-focus', URL_ACCENT);
  document.documentElement.style.setProperty('--pri-fond', URL_ACCENT);
  document.documentElement.style.setProperty('--pri-bord', URL_ACCENT);
}

function getScrollPanneauActif() {
  const pan = document.querySelector('.panneau:not([hidden])');
  if (pan && pan.scrollHeight > pan.clientHeight + 2) return { el: pan, top: pan.scrollTop };
  return { el: window, top: window.scrollY || document.documentElement.scrollTop || 0 };
}
function restaurerScrollPanneau(snap) {
  if (!snap) return;
  const apply = () => {
    if (snap.el === window) window.scrollTo(0, snap.top);
    else if (snap.el && snap.el.isConnected) snap.el.scrollTop = snap.top;
  };
  apply();
  requestAnimationFrame(apply);
}
function preserverScrollPanneau(fn) {
  const snap = getScrollPanneauActif();
  const res = fn();
  if (res && typeof res.then === 'function') {
    return res.finally(() => restaurerScrollPanneau(snap));
  }
  restaurerScrollPanneau(snap);
  return res;
}
if (/^\d+(px|rem|em|%)$/.test(URL_RADIUS)) {
  document.documentElement.style.setProperty('--embed-radius', URL_RADIUS);
  document.documentElement.style.setProperty('--carte-rayon', URL_RADIUS);
}
if (/^\d+(px|rem|em)$/.test(URL_PADDING)) {
  document.documentElement.style.setProperty('--embed-pad', URL_PADDING);
}
let embedProjectPending = URL_PROJECT;
let readOnlyAuthMode = URL_READONLY;
let narrowStudioPane = 'editor';

const $ = (s, r = document) => r.querySelector(s);
const nomDossier = p => (p || '').replace(/[\\/]+$/, '').split(/[\\/]/).pop() || p || '-';

const projCustomIconMap = new Map();
const normIconPath = d => String(d || '').trim().replace(/[\\/]+$/, '').toLowerCase();
function aIconeCustomDossier(dossier) {
  const k = normIconPath(dossier);
  return k ? projCustomIconMap.get(k) === true : false;
}
function enregistrerIconesCustom(m) {
  if (!m || typeof m !== 'object') return;
  if (m.dossier && typeof m.hasCustomIcon === 'boolean') {
    projCustomIconMap.set(normIconPath(m.dossier), m.hasCustomIcon);
  }
  for (const list of [m.instances, m.permanentes]) {
    if (!Array.isArray(list)) continue;
    for (const item of list) {
      if (item && item.dossier && typeof item.hasCustomIcon === 'boolean') {
        projCustomIconMap.set(normIconPath(item.dossier), item.hasCustomIcon);
      }
    }
  }
}
function urlIconeProjet(dossier) {
  if (!dossier) return './icone.png';
  return `/api/project-icon?path=${encodeURIComponent(dossier)}&t=${encodeURIComponent(JETON)}`;
}
function creerIconeProjet(dossier, cls = 'proj-ico-sm', taille = 16, forceCustom) {
  const isCustom = typeof forceCustom === 'boolean' ? forceCustom : aIconeCustomDossier(dossier);
  const img = Object.assign(document.createElement('img'), {
    className: `proj-ico ${cls}${isCustom ? ' has-custom-ico' : ''}`.trim(),
    alt: '',
    width: taille,
    height: taille,
    loading: 'lazy',
    src: urlIconeProjet(dossier),
  });
  img.onerror = () => { img.onerror = null; img.classList.remove('has-custom-ico'); img.src = './icone.png'; };
  return img;
}
function majIconeProjetEl(img, dossier, forceCustom) {
  if (!img) return;
  if (!dossier) {
    img.hidden = true;
    img.dataset.dossier = '';
    img.classList.remove('has-custom-ico');
    return;
  }
  img.hidden = false;
  const isCustom = typeof forceCustom === 'boolean' ? forceCustom : aIconeCustomDossier(dossier);
  img.classList.toggle('has-custom-ico', isCustom);
  if (img.dataset.dossier === dossier) return;
  img.dataset.dossier = dossier;
  img.onerror = () => { img.onerror = null; img.classList.remove('has-custom-ico'); img.src = './icone.png'; };
  img.src = urlIconeProjet(dossier);
}
let dernierFaviconDossier = null;
function majFaviconFenetre(dossier) {
  if (EMBED_MODE) return;
  const clean = dossier || '';
  if (clean === dernierFaviconDossier) return;
  dernierFaviconDossier = clean;
  const href = clean ? urlIconeProjet(clean) : './favicon.ico';
  const links = document.querySelectorAll('link[rel="icon"], link[rel="shortcut icon"]');
  if (links.length) {
    for (const lnk of links) {
      if (clean) {
        lnk.removeAttribute('type');
        lnk.removeAttribute('sizes');
      }
      lnk.href = href;
    }
  } else if (document.head) {
    const lnk = document.createElement('link');
    lnk.rel = 'icon';
    lnk.href = href;
    document.head.appendChild(lnk);
  }
}

// ---- Languages ----
let TEXTES = { fr: {}, en: {} };
let langue = (URL_LANG === 'fr' || URL_LANG === 'en') ? URL_LANG : (document.documentElement.lang === 'fr' ? 'fr' : 'en');   // sent by the server in the saved language
// "{count} file(s)": the ending follows the number that comes before it in the sentence.
function accorder(texte, vars) {
  if (!/\((?:e?s|x)\)/.test(texte)) return texte;
  const regle = new Intl.PluralRules(langue);
  return texte.replace(/\{(\w+)\}([^{]*)/g, (tout, k, suite) => {
    const n = parseFloat(vars[k]);
    if (!Number.isFinite(n)) return tout;
    return `{${k}}` + suite.replace(/\((e?s|x)\)/g, regle.select(n) === 'one' ? '' : '$1');
  });
}
function t(cle, vars = {}) {
  const dict = TEXTES[langue] || TEXTES.en || {};
  let s = accorder(dict[cle] ?? (TEXTES.en && TEXTES.en[cle]) ?? cle, vars);
  for (const [k, v] of Object.entries(vars)) s = s.replaceAll(`{${k}}`, String(v));
  return s;
}

const ETAT_CLES = {
  eteint: () => t('ui.state.eteint'),
  allumage: () => t('ui.state.allumage'),
  allume: () => t('ui.state.allume'),
  extinction: () => t('ui.state.extinction'),
  nettoyage: () => t('ui.state.nettoyage'),
  erreur: () => t('ui.state.erreur'),
};
const RAISON_CLES = {
  allumer: () => t('ui.reason.allumer'),
  eteindre: () => t('ui.reason.eteindre'),
  garder: () => t('ui.reason.garder'),
  lien: () => t('ui.reason.lien'),
  cle: () => t('ui.reason.cle'),
  icone: () => t('ui.reason.icone'),
};

let dernierEtat = null, dernierMcp = null, dernierReseau = null, arbreCoupeActuel = false, arbreLongueur = 0;
let mcpEtaitEnMarche = null;
let instancePort = URL_INSTANCE || Number(localStorage.getItem('instance_port') || '0');
let sessionFiltre = '';
// What the window shows: one project and one session filter. Any change goes through choisirProjet() or resetVueStudio(), which
// bump vueGen: an answer asked for before the change belongs to another view and must not be painted (vueGardee).
let vueGen = 0;
let vuePort = instancePort, vueDossier = '';
let portArrete = 0;                 // the project on screen when it is known to be stopped
const brouillonsGardes = new Map(); // project folder -> unsaved drafts of a project that left the screen
let vueMultiPref = localStorage.getItem('studio_vue_multi') === '1';
let vueMultiLayout = ['grid', 'cols', 'rows'].includes(localStorage.getItem('studio_multi_layout'))
  ? localStorage.getItem('studio_multi_layout')
  : 'grid';
let vueMultiActifsSeulement = localStorage.getItem('studio_multi_actifs') === '1';
let vueMultiActive = false;
let multiSseSource = null;
let multiSseKey = '';
let multiSseActif = false;
let _integrerModPromise = null;
let studioIdePref = localStorage.getItem('studio_ide_mode') === '1';
const ideDrafts = new Map();
const ideRenderedJobIds = new Set();
let ideSaving = false;
let ideActiveJob = null;
let ideCmdHistory = [];
try {
  const rawHist = JSON.parse(sessionStorage.getItem('studio_ide_cmd_hist') || '[]');
  if (Array.isArray(rawHist)) ideCmdHistory = rawHist.slice(0, 60);
} catch {}
let ideCmdHistIdx = -1;
function estModeIdeActif() {
  return Boolean(studioIdePref && !vueMultiActive && !readOnlyAuthMode && !EMBED_MODE);
}
let majModeIdeUI = () => {};
let syncIdePourFichier = async () => false;
let rechargerBrouillon = async () => {};
let arreterSuiviJobIde = () => {};
let instancesConnues = [];
let filtreAppelsMode = ['all', 'errors', 'read', 'write'].includes(localStorage.getItem('seance_filtre_appels'))
  ? localStorage.getItem('seance_filtre_appels')
  : 'all';
const appelsOuverts = new Set();
function sauverPrefs(patch) {
  if (readOnlyAuthMode || EMBED_MODE) return;
  if (!patch || typeof patch !== 'object' || !Object.keys(patch).length) return;
  garderPreference('prefs', patch);
}
// What the user just chose, by route and name, with the rank of its save (Infinity until then): an answer asked before
// that save does not undo it (`avecChoixRecents`).
const choixRecents = new Map(), envoisReglages = new Map();
let rangReglages = 0;
function garderPreference(chemin, corps) {
  const e = envoisReglages.get(chemin) || { corps: null, parti: null, envoi: null };
  envoisReglages.set(chemin, e);
  for (const [nom, valeur] of Object.entries(corps)) choixRecents.set(`${chemin}.${nom}`, { valeur, rang: Infinity });
  e.corps = { ...e.corps, ...corps };
  // One at a time: two saves on their way together can arrive in the wrong order, and the older choice would stay.
  e.envoi ||= (async () => {
    while (e.corps) {
      const lot = e.parti = e.corps;
      e.corps = null;
      const r = await api(chemin, lot).catch(() => null);
      // Without a word, a preference that could not be saved would come back to its old value at the next start.
      if (r && r.ok === false) toast(r.message, true);
      rangReglages++;
      for (const [nom, valeur] of Object.entries(lot)) {
        const choix = choixRecents.get(`${chemin}.${nom}`);
        if (choix.valeur === valeur) choix.rang = rangReglages;
      }
      e.parti = null;
    }
    e.envoi = null;
  })();
  return e.envoi;
}
// `lu`: the settings of `chemin` in an answer asked when the rank was `rangVu`.
function avecChoixRecents(chemin, lu, rangVu) {
  const plus = {};
  for (const [cle, choix] of choixRecents) if (choix.rang > rangVu && cle.startsWith(chemin + '.')) plus[cle.slice(chemin.length + 1)] = choix.valeur;
  return { ...lu, ...plus };
}
// A choice without an answer yet leaves with the page.
addEventListener('pagehide', () => {
  for (const [chemin, e] of envoisReglages) {
    if (e.envoi) fetch('./api/' + chemin, { method: 'POST', keepalive: true, headers: { 'X-Token': JETON, 'Content-Type': 'application/json' }, body: JSON.stringify({ ...e.parti, ...e.corps }) }).catch(() => {});
  }
});
let appVersion = '';
let dernierUpdate = null;
let updateDismissedVer = sessionStorage.getItem('upd_dismissed') || '';
let densiteCompacte = URL_DENSITY ? URL_DENSITY === 'compact' : localStorage.getItem('densite') === 'compact';
let animationsReduites = localStorage.getItem('reduced_motion') === '1';
const MQ_MOUVEMENT_REDUIT = matchMedia('(prefers-reduced-motion: reduce)');
let ANIME = !animationsReduites && !MQ_MOUVEMENT_REDUIT.matches;
let notifsActives = localStorage.getItem('notif_sound') !== '0';
let notifAgentAsk = localStorage.getItem('notif_agent_ask') !== '0';
let confirmDestructive = localStorage.getItem('confirm_destructive') !== '0';
const DEFAULT_AGENT_IDLE_ALERT_MIN = 5;
let agentIdleAlertMin = (() => {
  const raw = localStorage.getItem('agent_idle_alert_min');
  if (raw === null) return DEFAULT_AGENT_IDLE_ALERT_MIN;
  const n = parseInt(raw, 10);
  return Number.isFinite(n) && n >= 0 && n <= 120 ? n : DEFAULT_AGENT_IDLE_ALERT_MIN;
})();
let confirmCallback = null;
let hostTasksListe = [];
let mcpServersListe = [];
let discoveredMcpListe = [];
let computerUsePresetsListe = [];
let computerUseEnvInfo = null;
let lspServersListe = [];
let detectedLspListe = [];
let mcpHarnessFiltre = '';
let reglagesProjet = '';
let reglagesProjetsListe = [];
let filtreModifiesSeulement = false;
let envInfo = null;
let settingsView = localStorage.getItem('settings_view') === 'all' ? 'all' : 'essential';
const SETTINGS_VALID_CATS = new Set(['general', 'security', 'sandbox', 'integrations', 'system', 'diagnostics', 'all', 'danger']);
const SETTINGS_GLOBAL_ONLY_CATS = new Set(['general', 'system', 'diagnostics', 'danger']);
let settingsCategory = SETTINGS_VALID_CATS.has(localStorage.getItem('settings_cat')) ? localStorage.getItem('settings_cat') : 'general';
let onboardingDone = localStorage.getItem('onboarding_done') === '1';
let onboardingAutoChecked = false;
let configuredSandboxEngine = 'docker';
let configuredCustomCli = '';
let configuredTunnel = 'cloudflare';
let configuredTrustMode = 'standard';
function choisirPortee(dossier) {
  if (reglagesProjet !== (dossier || '')) fermerConfirm();
  reglagesProjet = dossier || '';
}
async function ouvrirReglagesProjet(dossier) {
  choisirPortee(dossier);
  filtreModifiesSeulement = false;
  if ($('#cb-filtre-modifies')) $('#cb-filtre-modifies').checked = false;
  ouvrirOnglet('reglages');
  await chargerConfig();
}
let favorisDossiers = (() => { try { return JSON.parse(localStorage.getItem('dossiers_favoris') || '[]'); } catch { return []; } })();
const SESSION_COULEURS = ['#38bdf8', '#a855f7', '#10b981', '#f59e0b', '#ec4899', '#6366f1'];
const sessionMetaMap = new Map();
let chatAliases = (() => { try { return JSON.parse(localStorage.getItem('studio_chat_names') || '{}'); } catch { return {}; } })();
function sauverAliasChat(id, nom) {
  const clean = String(nom || '').trim().slice(0, 80);
  if (clean) chatAliases[id] = clean;
  else delete chatAliases[id];
  try { localStorage.setItem('studio_chat_names', JSON.stringify(chatAliases)); } catch {}
  const prev = sessionMetaMap.get(id);
  if (prev) {
    prev.title = clean;
    prev.hasExplicitTitle = Boolean(clean);
    prev.focus = clean || prev.autoFocus || '';
    prev.label = prev.focus ? `${prev.baseLabel} · ${prev.focus}` : prev.baseLabel;
  }
  if (!readOnlyAuthMode && id) {
    api('session-title', { sessionId: id, title: clean, port: (vueMultiActive ? portCibleSeance() : instancePort) || 0 }).catch(() => {});
  }
  if ($('#sessions-pilules')) $('#sessions-pilules').dataset.sig = '';
  if ($('#studio-sessions-strip')) $('#studio-sessions-strip').dataset.sig = '';
  if ($('#mcp-sessions')) $('#mcp-sessions').dataset.sig = '';
  if (typeof majOngletsEditeur === 'function') majOngletsEditeur();
  if (typeof majCarteDots === 'function') majCarteDots();
  if (dernierMcp && typeof majBandeauSessionsStudio === 'function') {
    const sl = (dernierMcp.sessions || []).filter(s => s.active > 0 || s.calls > 0 || s.title);
    majBandeauSessionsStudio(sl, dernierMcp.enCours || []);
    majSessionsSeance(sl);
  }
}
function ouvrirRenommageSession(sid) {
  if (!sid) return;
  const meta = infoSession(sid);
  const cur = chatAliases[sid] || (meta && meta.title) || '';
  const next = window.prompt(t('ui.studio.chat_rename_prompt'), cur);
  if (next !== null) sauverAliasChat(sid, next);
}
function formaterDureeCompacte(sec) {
  const s = Math.max(0, Math.floor(Number(sec) || 0));
  if (s < 60) return `${s}s`;
  if (s < 3600) {
    const m = Math.floor(s / 60);
    const rem = s % 60;
    return (rem > 0 && m < 10) ? `${m}m ${String(rem).padStart(2, '0')}s` : `${m}m`;
  }
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  return `${h}h ${String(m).padStart(2, '0')}m`;
}
function formaterIdleSession(sec) {
  const n = Math.max(0, Number(sec) || 0);
  if (n < 5) return t('ui.studio.session_idle_now');
  if (n < 60) return t('ui.studio.session_idle_sec', { sec: Math.round(n) });
  if (n < 3600) return t('ui.studio.session_idle_min', { min: Math.floor(n / 60) });
  return t('ui.studio.session_idle_hr', { hr: Math.floor(n / 3600), min: Math.floor((n % 3600) / 60) });
}
function calculerIdleSecSession(s, nowMs = Date.now()) {
  if (!s || Number(s.active || 0) > 0) return 0;
  if (s.lastActionAt) {
    const ts = Date.parse(s.lastActionAt);
    if (Number.isFinite(ts)) return Math.max(0, Math.floor((nowMs - ts) / 1000));
  }
  if (s.idleSec != null && Number.isFinite(Number(s.idleSec))) {
    return Math.max(0, Math.floor(Number(s.idleSec)));
  }
  if (s.lastSeen) {
    const ts = Date.parse(s.lastSeen);
    if (Number.isFinite(ts)) return Math.max(0, Math.floor((nowMs - ts) / 1000));
  }
  return 0;
}
function obtenirInactiviteMcp(m, nowMs = Date.now()) {
  if (!m || !m.enMarche) return null;
  if (Array.isArray(m.enCours) && m.enCours.length > 0) return null;
  const sessList = Array.isArray(m.sessions) ? m.sessions : [];
  let best = null;
  for (const s of sessList) {
    if (!s || Number(s.active || 0) > 0 || Number(s.calls || 0) <= 0) continue;
    const sec = calculerIdleSecSession(s, nowMs);
    const tsMs = s.lastActionAt && Number.isFinite(Date.parse(s.lastActionAt))
      ? Date.parse(s.lastActionAt)
      : (nowMs - sec * 1000);
    if (!best || sec < best.idleSec) {
      best = { idleSec: sec, sinceMs: tsMs, session: s };
    }
  }
  if (best) return best;
  const derniers = Array.isArray(m.derniers) ? m.derniers : [];
  if (derniers.length && derniers[0] && derniers[0].ts) {
    const ts = Date.parse(derniers[0].ts);
    if (Number.isFinite(ts)) {
      return { idleSec: Math.max(0, Math.floor((nowMs - ts) / 1000)), sinceMs: ts, session: null };
    }
  }
  return null;
}
// Where each agent lives: the chat, site, browser profile and account of its tab, as the browser shows them.
let ongletsAgents = new Map(); // session -> { titre, site, profil, compte }
const ONGLETS_AGENTS_MS = 15000;
let ongletsAgentsLusA = 0;
function lireOngletsAgents(sessList) {
  if (!(sessList || []).length || readOnlyAuthMode || Date.now() - ongletsAgentsLusA < ONGLETS_AGENTS_MS) return;
  ongletsAgentsLusA = Date.now();
  api('browser/tabs').then(r => {
    const lus = new Map();
    const onglets = (r.browsers || []).flatMap(b => b.tabs || []);
    for (const o of onglets) {
      const ou = { titre: titreDiscussion(o.title), site: o.site, profil: o.profile ? o.profile.name : '', compte: o.account || (o.profile ? o.profile.account : '') };
      for (const a of agentsDeLOnglet(r.agents || [], o, onglets)) for (const id of [a.id, ...(a.ids || [])]) lus.set(id, ou);
    }
    ongletsAgents = lus;
  }).catch(() => {}); // the agent keeps the name it gave itself
}
const ouEstAgent = id => {
  const o = ongletsAgents.get(id);
  return o ? [o.profil && t('ui.browser.in_profile', { profile: o.profil }), o.compte].filter(Boolean).join(' · ') : '';
};
// One colour per agent, the same in Solo and in Multi, free among the agents on screen.
const couleursAgents = new Map();
function couleurAgent(id) {
  if (!couleursAgents.has(id)) {
    const vus = [...sessionMetaMap.keys(), ...[...multiStates.values()].filter(s => s.agent).map(s => s.agent.sessions[0].id)];
    const prises = new Set(vus.map(k => couleursAgents.get(k)));
    couleursAgents.set(id, SESSION_COULEURS.find(c => !prises.has(c)) || SESSION_COULEURS[couleursAgents.size % SESSION_COULEURS.length]);
  }
  return couleursAgents.get(id);
}
function syncSessionsMeta(sessList) {
  lireOngletsAgents(sessList);
  const actifs = new Set((sessList || []).map(s => s.id));
  for (const k of [...sessionMetaMap.keys()]) if (!actifs.has(k)) sessionMetaMap.delete(k);
  for (const s of (sessList || [])) {
    const ongletTitre = ongletsAgents.get(s.id)?.titre || '';
    const srvTitle = ongletTitre || String(s.title || '').trim();
    const alias = String(chatAliases[s.id] || '').trim();
    const effectiveTitle = alias || srvTitle;
    const baseLabel = effectiveTitle ? String(s.label || 'S1').replace(/ #\d+$/, '') : (s.label || 'S1'); // a name needs no number
    const autoFocus = effectiveTitle ? '' : String(s.autoFocus || '').trim();
    const focus = effectiveTitle || autoFocus;
    const label = alias || ongletTitre || !s.displayName
      ? (focus ? `${baseLabel} · ${focus}` : baseLabel)
      : s.displayName;
    const prev = sessionMetaMap.get(s.id);
    if (prev) {
      prev.baseLabel = baseLabel;
      prev.title = effectiveTitle;
      prev.autoFocus = autoFocus;
      prev.hasExplicitTitle = Boolean(effectiveTitle);
      prev.focus = focus;
      prev.label = label;
      prev.active = Number(s.active || 0);
      prev.activeTool = String(s.activeTool || '');
      prev.activeTarget = String(s.activeTarget || '');
      prev.idleSec = Number(s.idleSec || 0);
      prev.calls = Number(s.calls || 0);
      prev.errors = Number(s.errors || 0);
      prev.client = String(s.client || '');
      if (s.lastZone) prev.lastZone = s.lastZone;
      if (s.lastTool) prev.lastTool = s.lastTool;
      if (s.lastTarget !== undefined) prev.lastTarget = String(s.lastTarget || '');
      if (Array.isArray(s.recentTargets)) prev.recentTargets = s.recentTargets;
      continue;
    }
    const couleur = couleurAgent(s.id);
    sessionMetaMap.set(s.id, {
      id: s.id,
      baseLabel,
      title: effectiveTitle,
      autoFocus,
      hasExplicitTitle: Boolean(effectiveTitle),
      focus,
      label,
      couleur,
      active: Number(s.active || 0),
      activeTool: String(s.activeTool || ''),
      activeTarget: String(s.activeTarget || ''),
      idleSec: Number(s.idleSec || 0),
      calls: Number(s.calls || 0),
      errors: Number(s.errors || 0),
      client: String(s.client || ''),
      lastZone: s.lastZone || 'project',
      lastTool: s.lastTool || '',
      lastTarget: String(s.lastTarget || ''),
      recentTargets: Array.isArray(s.recentTargets) ? s.recentTargets : []
    });
  }
  if (typeof majCarteDots === 'function') majCarteDots();
}
function infoSession(id) {
  if (!id) return null;
  if (sessionMetaMap.has(id)) return sessionMetaMap.get(id);
  const alias = String(chatAliases[id] || '').trim();
  const info = {
    id, baseLabel: 'S1', title: alias, autoFocus: '', hasExplicitTitle: Boolean(alias),
    focus: alias, label: alias || 'S1', couleur: couleurAgent(id),
    active: 0, activeTool: '', activeTarget: '', idleSec: 0, calls: 0, errors: 0, client: '',
    lastZone: 'project', lastTool: '', lastTarget: '', recentTargets: []
  };
  sessionMetaMap.set(id, info);
  return info;
}
function libelleSessionAlerte(sid, obj = null, sessionsList = null) {
  if (obj && obj.sessionDisplay) return String(obj.sessionDisplay);
  if (sid && sessionMetaMap.has(sid)) return sessionMetaMap.get(sid).label;
  if (sid && Array.isArray(sessionsList)) {
    const found = sessionsList.find(s => s && s.id === sid);
    if (found) {
      const alias = String(chatAliases[sid] || '').trim();
      if (alias) return `${found.label || 'Agent'} · ${alias}`;
      if (found.displayName) return String(found.displayName);
      if (found.title) return `${found.label || 'Agent'} · ${found.title}`;
      if (found.label) return String(found.label);
    }
  }
  if (obj && obj.sessionLabel) {
    return obj.sessionTitle ? `${obj.sessionLabel} · ${obj.sessionTitle}` : String(obj.sessionLabel);
  }
  return 'Agent';
}
const echappeHtml = s => String(s ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);
function badgeSessionCourt(s) {
  if (!s) return 'S1';
  const base = String(s.title || s.baseLabel || s.label || 'S1').trim();
  return base.length > 18 ? base.slice(0, 17) + '…' : base;
}
function badgeSessionHtml(id) {
  if (sessionMetaMap.size < 2) return '';
  const s = infoSession(id);
  return s ? `<span class="sess-tag" style="--sess-c:${echappeHtml(s.couleur)}" title="${echappeHtml(s.label)}">${echappeHtml(badgeSessionCourt(s))}</span>` : '';
}
const GEAR_SVG_HTML = '<span class="barre-agents-gear" aria-hidden="true"><svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3.2"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.01a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51h.01a1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.01a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/></svg></span>';
function animerCopie(el) {
  if (!el) return;
  el.classList.add('copie-ok');
  setTimeout(() => el.classList.remove('copie-ok'), 1100);
}
function pulseElement(el, cls, ms = 650) {
  if (!ANIME || !el || !el.isConnected) return;
  const timers = el._pulseTimers || (el._pulseTimers = {});
  if (timers[cls]) { clearTimeout(timers[cls]); delete timers[cls]; }
  const arm = () => {
    if (!el.isConnected) return;
    el.classList.add(cls);
    timers[cls] = setTimeout(() => {
      delete timers[cls];
      if (el.isConnected) el.classList.remove(cls);
    }, ms);
  };
  if (el.classList.contains(cls)) {
    el.classList.remove(cls);
    requestAnimationFrame(arm);
  } else {
    arm();
  }
}
const projTransitions = new Map();
let updInstalling = false;
function majGlobalProgress() {
  const bar = $('#global-progress');
  if (!bar) return;
  const etatBusy = !!(dernierEtat && ['allumage', 'extinction', 'nettoyage'].includes(dernierEtat.etat));
  bar.hidden = !(etatBusy || compression || updInstalling || projTransitions.size > 0);
}
function majSandboxStepper(e) {
  const box = $('#sandbox-stepper');
  if (!box) return;
  const visible = e && ['allumage', 'allume', 'extinction', 'nettoyage', 'erreur'].includes(e.etat);
  box.hidden = !visible;
  if (!visible) return;
  const steps = [...box.querySelectorAll('[data-sb-step]')];
  const txt = `${(e.details || []).join(' ')} ${(e.msg && e.msg.texte) || ''}`.normalize('NFD').replace(/[\u0300-\u036f]/g, '').toLowerCase();
  let activeIdx = 1;
  if (/drive|synchro|rclone/.test(txt)) activeIdx = 0;
  else if (/garde|guard|reseau|network/.test(txt)) activeIdx = 2;
  else if (/pret|ready|allume/.test(txt)) activeIdx = 3;
  for (const el of steps) {
    const idx = Number(el.dataset.sbStep);
    el.classList.remove('done', 'active', 'err');
    if (e.etat === 'allume') el.classList.add('done');
    else if (e.etat === 'allumage') {
      if (idx < activeIdx) el.classList.add('done');
      else if (idx === activeIdx) el.classList.add('active');
    } else if (e.etat === 'extinction' || e.etat === 'nettoyage') {
      if (idx < 3) el.classList.add('done');
      else el.classList.add('active');
    } else if (e.etat === 'erreur') {
      if (idx < activeIdx) el.classList.add('done');
      else if (idx === activeIdx) el.classList.add('err');
    }
  }
}
function majHealthUI(state, ms = 0) {
  const pill = $('#seance-health-pill'), txt = $('#seance-health-txt');
  if (!pill || !txt) return;
  pill.className = 'health-pill ' + state;
  if (state === 'ok') txt.textContent = t('ui.session.health_ok', { ms: Math.max(1, Math.round(ms)) });
  else if (state === 'warn') txt.textContent = t('ui.session.health_reconnecting');
  else txt.textContent = t('ui.session.health_offline');
}
function lancerOndeClic(ev) {
  if (!ANIME || !ev || !ev.isTrusted || ev.button !== 0) return;
  const cible = ev.target && ev.target.closest('button, summary, .interrupteur, .f.cliquable, .fil-item.cliquable, .chg-item, .inst-pill, .agent.cliquable, .ed-tab, .insp-tab');
  if (!cible || cible.disabled || cible.classList.contains('en-cours')) return;
  const o = Object.assign(document.createElement('span'), { className: 'clic-onde' });
  o.style.left = ev.clientX + 'px';
  o.style.top = ev.clientY + 'px';
  document.body.append(o);
  setTimeout(() => o.remove(), 450);
}
document.addEventListener('pointerdown', lancerOndeClic, { passive: true });
async function avecChargement(el, fn) {
  if (!el) return fn();
  el.classList.add('en-cours');
  el.setAttribute('aria-busy', 'true');
  try { return await fn(); }
  finally {
    el.classList.remove('en-cours');
    el.removeAttribute('aria-busy');
  }
}
function mcpQuery(extra = '') {
  const p = new URLSearchParams(extra);
  if (instancePort) p.set('port', String(instancePort));
  if (sessionFiltre) p.set('session', sessionFiltre);
  const s = p.toString();
  return s ? '?' + s : '';
}
const IMAGE_STUDIO = /\.(png|jpe?g|gif|webp|bmp|ico)$/i;
// <img> node for an image file shown in the editor, the preview or a Multi tile (served by /api/scene-raw).
// An <img src> cannot send the X-Token header, so the bytes are fetched and shown through a blob URL.
function imageStudio(chemin, port) {
  const url = port
    ? `./api/scene-raw?${new URLSearchParams({ path: chemin, port: String(port) })}`
    : `./api/scene-raw${mcpQuery(`path=${encodeURIComponent(chemin)}`)}`;
  const img = Object.assign(document.createElement('img'), { className: 'studio-image', alt: chemin });
  fetch(url, { headers: { 'X-Token': JETON } })
    .then(r => (r.ok ? r.blob() : Promise.reject(new Error(String(r.status)))))
    .then(blob => {
      img.onload = () => URL.revokeObjectURL(img.src);
      img.src = URL.createObjectURL(blob);
    })
    .catch(() => img.replaceWith(Object.assign(document.createElement('div'), { className: 'l saut', textContent: chemin })));
  return img;
}
function vueGardee() { const g = vueGen; return () => g === vueGen; }
function dossierDuPort(port) {
  const connu = instancesConnues.find(i => i.port === port) || (dernierMcp && dernierMcp.port === port ? dernierMcp : null);
  return (connu && connu.dossier) || '';
}
function choisirProjet(port, { filtre = '', memoriser = true } = {}) {
  instancePort = port;
  if (memoriser) {
    localStorage.setItem('instance_port', String(port));
    sauverPrefs({ selectedPort: port });
  }
  sessionFiltre = filtre;
  resetVueStudio();
}
// Unsaved drafts follow their project: kept aside when it leaves the screen, back when it returns.
function echangerBrouillons() {
  const cle = () => vueDossier || String(vuePort);
  const sales = [...ideDrafts].filter(([, d]) => d.dirty);
  if (sales.length) brouillonsGardes.set(cle(), sales);
  ideDrafts.clear();
  vuePort = instancePort;
  vueDossier = dossierDuPort(instancePort);
  const rendus = brouillonsGardes.get(cle()) || [];
  brouillonsGardes.delete(cle());
  for (const [chemin, d] of rendus) {
    ideDrafts.set(chemin, d);
    fichiersTouches.set(chemin, entreeOuverte(chemin));
    ajouterOnglet(chemin);
  }
}
const aBrouillonNonEnregistre = () => brouillonsGardes.size > 0 || [...ideDrafts.values()].some(d => d.dirty);
// An <img> or a link cannot send the X-Token header: the bytes are fetched, then shown through a blob URL.
function chargerCapture(img, url, { lien = null, frais = false } = {}) {
  if (img.dataset.demande === url && img.src && !frais) { if (lien) lien.href = img.src; return; }
  img.dataset.demande = url;
  if (lien) lien.hidden = true;
  fetch(url, { headers: { 'X-Token': JETON } })
    .then(r => (r.ok ? r.blob() : Promise.reject(new Error(String(r.status)))))
    .then(blob => {
      if (img.dataset.demande !== url) return;
      if (img.src.startsWith('blob:')) URL.revokeObjectURL(img.src);
      img.src = URL.createObjectURL(blob);
      if (lien) { lien.href = img.src; lien.hidden = NATIVE_MODE; }   // the native window opens http(s) links only
    })
    .catch(() => { if (img.dataset.demande === url) { img.removeAttribute('src'); delete img.dataset.demande; } });
}
function resetVueStudio() {
  vueGen++;
  fermerConfirm();
  arreterReflexion();
  effacerCurseurs();
  fichiersActifsParAgent.clear();
  activeStartTimes.clear();
  directVu = false; etaitActifLive = false;
  racine = null; sceneDepuis = 0; sceneVue = false; rafraichirArbre = true;
  attente.length = 0; vus.clear();
  fichiersTouches.clear(); ordreOngletsEd.length = 0; fichierAffiche = null;
  echangerBrouillons(); ideRenderedJobIds.clear();
  hunksActuels = [];
  for (const id of ['#ed-copier', '#ed-copier-chemin', '#ed-ouvrir-os', '#ed-prev-hunk', '#ed-next-hunk']) if ($(id)) $(id).disabled = true;
  if (typeof arreterSuiviJobIde === 'function') arreterSuiviJobIde();
  if ($('#ide-editor-wrap')) $('#ide-editor-wrap').hidden = true;
  if ($('#ide-conflict-bar')) $('#ide-conflict-bar').hidden = true;
  if ($('#editeur')) $('#editeur').hidden = false;
  $('#ed-code').replaceChildren(); $('#ed-vide').hidden = false;
  majOngletsEditeur();
  $('#ed-titre').textContent = t('ui.studio.editor_idle'); $('#ed-titre').className = '';
  if ($('#ed-sess-badge')) { $('#ed-sess-badge').hidden = true; $('#ed-sess-badge').innerHTML = ''; }
  if ($('#ed-badge')) { $('#ed-badge').hidden = true; $('#ed-badge').textContent = ''; }
  $('#ed-stats').hidden = true; $('#reperes').replaceChildren(); $('#ed-annuler').hidden = true;
  $('#fil-liste').replaceChildren(); nbFil = 0; $('#fil-compte').textContent = '0';
  nbTours = 0; dernierTourTs = 0; tourCourantEl = null; tourCourantCount = 0;
  if ($('#chg-liste')) $('#chg-liste').replaceChildren();
  if ($('#chg-compte')) $('#chg-compte').textContent = '0';
  if (typeof arreterReplay === 'function') arreterReplay(false);
  if (typeof archiveMode !== 'undefined') archiveMode = null;
  historiqueScene.length = 0; timelineIdx = -1;
  if (typeof majBarreTimeline === 'function') majBarreTimeline();
  apercuBase = ''; apercuPage = '';
  apercuCapture = null; apercuDevUrl = '';
  if ($('#apercu-frame')) { $('#apercu-frame').hidden = true; $('#apercu-frame').removeAttribute('src'); delete $('#apercu-frame').dataset.liveUrl; }
  if ($('#apercu-capture-wrap')) $('#apercu-capture-wrap').hidden = true;
  if ($('#apercu-rich')) { $('#apercu-rich').hidden = true; $('#apercu-rich').replaceChildren(); }
  if ($('#apercu-vide')) $('#apercu-vide').hidden = false;
  if ($('#apercu-ouvrir')) $('#apercu-ouvrir').hidden = true;
  if ($('#insp-dot-apercu')) $('#insp-dot-apercu').hidden = true;
  if (typeof majBoutonsModeApercu === 'function') majBoutonsModeApercu();
  if ($('#studio-map')) { $('#studio-map').hidden = true; $('#studio-map').dataset.zone = 'project'; $('#studio-map').classList.remove('zone-outside', 'zone-web', 'zone-ext'); }
  if (typeof syncToggleMinimap === 'function') syncToggleMinimap();
  dernierFilSig = ''; dernierFilTs = 0; dernierFilEl = null; dernierFilCount = 1;
  $('#terminal').replaceChildren(); nbCmds = 0; $('#term-compte').textContent = '';
  $('#stat-cmds').textContent = '0'; $('#stat-modifies').textContent = '0';
  $('#mcp-direct').replaceChildren(); $('#mcp-direct').dataset.vide = t('ui.studio.waiting');
  if (typeof majPlanStudio === 'function') majPlanStudio(null);
}

function appliquerTextes() {
  document.documentElement.lang = langue;
  for (const el of document.querySelectorAll('[data-t]')) el.textContent = t(el.dataset.t);
  for (const el of document.querySelectorAll('[data-t-title]')) {
    const tip = t(el.dataset.tTitle);
    el.dataset.tooltip = tip;
    el.removeAttribute('title');
    if (el.classList.contains('mini-ico') && !el.getAttribute('aria-label')) el.setAttribute('aria-label', tip);
  }
  for (const el of document.querySelectorAll('[data-t-placeholder]')) el.placeholder = t(el.dataset.tPlaceholder);
  for (const el of document.querySelectorAll('[data-t-aria-label]')) el.setAttribute('aria-label', t(el.dataset.tAriaLabel));
  libelleFilm();
  if (typeof syncModalFilmEtat === 'function') syncModalFilmEtat();
  if (ongletActuel === 'integrer') rendrePanneauIntegrer();
  if (ongletActuel === 'navigateur') afficherPanneauNavigateur(true);
  if ($('#brand-version') && appVersion) {
    const updAvail = Boolean(dernierUpdate && dernierUpdate.updateAvailable && dernierUpdate.latestVersion);
    $('#brand-version').textContent = updAvail ? `v${appVersion} ↑` : 'v' + appVersion;
    $('#brand-version').classList.toggle('has-update', updAvail);
    $('#brand-version').hidden = false;
  }
  if (dernierEtat) afficherEtat(dernierEtat, true);
  if (dernierMcp) afficherMcp(dernierMcp);
  else $('#mcp-direct').dataset.vide = $('#mcp-direct').children.length ? '' : t('ui.studio.waiting');
  if (!$('#ed-titre').classList.contains('actif')) $('#ed-titre').textContent = t('ui.studio.editor_idle');
  const noteArbre = $('#arbre > p.doux');
  if (arbreLongueur) majCompteArbre();
  $('#terminal').dataset.vide = t('ui.studio.terminal_empty');
  $('#fil-liste').dataset.vide = t('ui.studio.feed_empty');
  if ($('#chg-liste')) $('#chg-liste').dataset.vide = t('ui.studio.changes_empty');
  if (nbCmds) $('#term-compte').textContent = t('ui.studio.cmd_count', { count: nbCmds });
  majBoutonSuivre();
  if (typeof majBarreTimeline === 'function') majBarreTimeline();
  if (typeof majPlanStudio === 'function' && dernierPlanData) { lastPlanSig = ''; majPlanStudio(dernierPlanData); }
  majStatutLive($('#zone-studio').classList.contains('travaille'));
  if (typeof majVueMultiUI === 'function') majVueMultiUI(true);
  if ($('#parcourir-perm') && !$('#parcourir-perm').disabled) $('#parcourir-perm').textContent = t('ui.launch.browse');
  for (const b of document.querySelectorAll('[data-lang-choice]')) {
    b.setAttribute('aria-pressed', String(b.dataset.langChoice === langue));
  }
  if (typeof majEnteteCategorieReglages === 'function') {
    const qCur = ($('#filtre-reglages')?.value || '').trim();
    majEnteteCategorieReglages(getEffectiveSettingsCategory(), Boolean(qCur || (reglagesProjet && filtreModifiesSeulement)));
  }
  if (dernierUpdate) majAffichageUpdate(dernierUpdate);
  if ($('#credits-version') && appVersion) $('#credits-version').textContent = t('ui.credits.version_label', { ver: appVersion });
  afficherTachesHote();
}

function scrollDansConteneur(el, conteneur, align = 'nearest', smooth = false) {
  if (!el || !conteneur) return;
  const er = el.getBoundingClientRect();
  const cr = conteneur.getBoundingClientRect();
  const relTop = er.top - cr.top + conteneur.scrollTop;
  let target = conteneur.scrollTop;
  if (align === 'center') {
    target = relTop - (conteneur.clientHeight / 2) + (er.height / 2);
  } else if (align === 'start') {
    target = relTop - 8;
  } else {
    if (er.top < cr.top) target = relTop;
    else if (er.bottom > cr.bottom) target = relTop - conteneur.clientHeight + er.height;
    else return;
  }
  const top = Math.max(0, Math.min(target, Math.max(0, conteneur.scrollHeight - conteneur.clientHeight)));
  if (smooth && typeof conteneur.scrollTo === 'function') conteneur.scrollTo({ top, behavior: 'smooth' });
  else conteneur.scrollTop = top;
}
function confirmerAction(message, onOk, opts) {
  const force = Boolean(opts && opts.always);
  if (!force && !confirmDestructive) {
    if (typeof onOk === 'function') {
      Promise.resolve(onOk()).catch(e => toast(e && e.message ? e.message : String(e), true));
    }
    return;
  }
  const box = $('#bandeau-confirm'), txt = $('#confirm-texte');
  if (!box || !txt) return;
  confirmCallback = onOk;
  if (!box.contains(document.activeElement)) confirmRetour = document.activeElement;
  txt.textContent = message;
  box.hidden = false;
  try { $('#btn-confirm-cancel')?.focus({ preventScroll: true }); } catch {}
}
let confirmRetour = null;   // where the keyboard focus was before the question
function fermerConfirm() {
  confirmCallback = null;
  const box = $('#bandeau-confirm');
  if (!box || box.hidden) return;
  const rendre = box.contains(document.activeElement) || document.activeElement === document.body;
  box.hidden = true;
  if (rendre && confirmRetour && confirmRetour.isConnected) confirmRetour.focus({ preventScroll: true });
  confirmRetour = null;
}
$('#btn-confirm-ok')?.addEventListener('click', async () => {
  const fn = confirmCallback;
  fermerConfirm();
  if (fn) await fn();
});
$('#btn-confirm-cancel')?.addEventListener('click', fermerConfirm);

async function api(chemin, corps) {
  if (corps && corps.port && corps.port === portArrete) throw new Error(t('ui.err.project_stopped', { folder: nomDossier(vueDossier) }));
  const opts = {
    method: corps === undefined ? 'GET' : 'POST',
    headers: { 'X-Token': JETON, 'Content-Type': 'application/json' },
    body: corps === undefined ? undefined : JSON.stringify(corps),
  };
  const timeoutMs = (chemin === 'action' || chemin === 'data-dir' || chemin === 'factory-reset') ? 30000 : 12000;
  if (typeof AbortSignal !== 'undefined' && typeof AbortSignal.timeout === 'function') {
    opts.signal = AbortSignal.timeout(timeoutMs);
  }
  const r = await fetch('./api/' + chemin, opts);
  if (!r.ok) {
    const j = await r.json().catch(() => ({}));
    throw new Error(j.erreur || j.error || r.statusText);
  }
  return r.json();
}

// Forward unhandled frontend JS errors to backend debug.log (sanitized, rate-limited)
let lastClientErrSig = '';
let lastClientErrAt = 0;
function reportClientError(scope, msg) {
  const clean = String(msg || '').trim().slice(0, 600);
  if (!clean) return;
  const now = Date.now();
  if (clean === lastClientErrSig && now - lastClientErrAt < 5000) return;
  lastClientErrSig = clean;
  lastClientErrAt = now;
  fetch('./api/debug', {
    method: 'POST',
    headers: { 'X-Token': JETON, 'Content-Type': 'application/json' },
    body: JSON.stringify({ action: 'client_error', level: 'ERROR', scope, message: clean }),
  }).catch(() => {});
}
window.addEventListener('error', ev => {
  reportClientError('ui.window', `${ev.message || 'JS error'} (${ev.filename || ''}:${ev.lineno || 0})`);
});
window.addEventListener('unhandledrejection', ev => {
  const r = ev.reason;
  reportClientError('ui.promise', r && r.message ? r.message : String(r || 'unhandled rejection'));
});

let toastMinuteur;
function toast(texte, erreur = false) {
  const tEl = $('#toast'); tEl.textContent = texte; tEl.hidden = false; tEl.dataset.type = erreur ? 'erreur' : 'ok';
  clearTimeout(toastMinuteur); toastMinuteur = setTimeout(() => { tEl.hidden = true; }, erreur ? 9000 : 5000);
}

// ---- Theme ----
let themesConnus = [];
function appliquerTheme(id) {
  const connu = themesConnus.find(th => th.id === id);
  for (const el of [document.documentElement, document.body]) {
    if (connu) el.dataset.mode = connu.mode || 'sombre';
    el.dataset.theme = id;
  }
}
// One tile per theme, drawn with the theme's own variables: what you see is what you get.
function rendreThemes(themes, choisi) {
  const zone = $('#theme'), sig = langue + themes.map(th => th.id).join();
  themesConnus = themes;
  if (zone.dataset.sig !== sig) {
    zone.dataset.sig = sig;
    zone.replaceChildren(...[['sombre', 'ui.settings.themes_dark'], ['clair', 'ui.settings.themes_light']].map(([mode, cle]) => {
      const liste = themes.filter(th => (th.mode || 'sombre') === mode);
      const groupe = document.createElement('section');
      groupe.append(Object.assign(document.createElement('h3'), { className: 'doux', textContent: `${t(cle)} · ${liste.length}` }));
      const grille = Object.assign(document.createElement('div'), { className: 'themes-grille' });
      for (const th of liste) {
        const tuile = Object.assign(document.createElement('label'), { className: 'theme-choix' });
        const radio = Object.assign(document.createElement('input'), { type: 'radio', name: 'theme', value: th.id });
        const vue = Object.assign(document.createElement('span'), { className: 'theme-tuile', innerHTML: '<span class="theme-carte"><b>Aa</b><i></i><i></i><u></u></span>' });
        vue.dataset.theme = th.id;
        vue.setAttribute('aria-hidden', 'true');
        tuile.append(radio, vue, Object.assign(document.createElement('span'), { className: 'theme-nom', textContent: t(`ui.theme.${th.id}`) }));
        grille.append(tuile);
      }
      groupe.append(grille);
      return groupe;
    }));
  }
  const radio = zone.querySelector(`input[value="${CSS.escape(choisi)}"]`);
  if (radio) radio.checked = true;
}
// The server sends the page already in the saved theme: a theme kept here could only be an older one.

// ---- Sandbox state ----
let dernierMsg = -1;
function majLibelleEtat() {
  if (!dernierEtat || !$('#libelle')) return;
  $('#libelle').textContent = ETAT_CLES[dernierEtat.etat] ? ETAT_CLES[dernierEtat.etat]() : dernierEtat.etat;
}
function afficherEtat(e, depuisTexte = false) {
  dernierEtat = e;
  document.body.dataset.etat = e.etat;
  majLibelleEtat();
  const ul = $('#details');
  const sigDetails = (e.details || []).join('\n');
  if (ul.dataset.sig !== sigDetails) {
    ul.dataset.sig = sigDetails;
    ul.replaceChildren(...e.details.map(txt => Object.assign(document.createElement('li'), { textContent: txt })));
  }
  for (const b of document.querySelectorAll('[data-action]')) {
    if (!Object.prototype.hasOwnProperty.call(e.boutons, b.dataset.action)) continue;
    if (b.dataset.action === 'lien' && dernierMcp && dernierMcp.lienValide === false) {
      b.disabled = true;
      b.title = dernierMcp.tunnelErreur || t('ui.link.not_ready');
      continue;
    }
    b.disabled = !e.boutons[b.dataset.action];
    b.title = b.disabled && RAISON_CLES[b.dataset.action]
      ? RAISON_CLES[b.dataset.action]()
      : (b.dataset.tTitle ? t(b.dataset.tTitle) : '');
  }
  const tiroir = document.querySelector('.tiroir-outils');
  if (tiroir && ['allumage', 'extinction', 'nettoyage', 'erreur'].includes(e.etat)) {
    tiroir.open = true;
  }
  const a = $('#alerte');
  a.hidden = e.etat !== 'erreur'; if (!a.hidden) a.textContent = e.msg.texte || t('ui.alert.last_op_failed');
  if (!depuisTexte && e.msg.n !== dernierMsg) { if (dernierMsg !== -1 && e.msg.texte) toast(e.msg.texte, e.msg.erreur); dernierMsg = e.msg.n; }
  if (e.update) majAffichageUpdate(e.update);
  if (e.updateProgress) majProgressionUpdate(e.updateProgress);
  if (e.reseau) {
    dernierReseau = e.reseau;
    majPiluleTunnel(dernierMcp);
    const rootBan = $('#bandeau-root-funnel'), rootTxt = $('#root-funnel-txt');
    if (rootBan && rootTxt) {
      if (e.reseau.rootRouteBlocked) {
        rootTxt.textContent = t('ui.banner.root_funnel_blocked', { target: e.reseau.rootRouteTarget || '/' });
        rootBan.hidden = false;
      } else {
        rootBan.hidden = true;
      }
    }
  }
  majSandboxStepper(e);
  majGlobalProgress();
  $('#connexion').hidden = true;
}
let mcpReqSeq = 0, mcpAppliedSeq = 0;
async function fetchMcpLatest() {
  const seq = ++mcpReqSeq, encore = vueGardee();
  const mcp = await api('mcp' + mcpQuery());
  if (seq < mcpAppliedSeq || !encore()) return null;
  mcpAppliedSeq = seq;
  return mcpDuProjetAffiche(mcp);
}
// The project on screen stopped or stopped answering: it stays on screen as stopped, another project's answer never replaces it.
function mcpDuProjetAffiche(m) {
  if (!m.enMarche || !vueDossier || !instancePort || m.port === instancePort) return m;
  return {
    enMarche: false, port: instancePort, dossier: vueDossier, readOnlyAuth: m.readOnlyAuth,
    instances: m.instances, permanentes: m.permanentes, erreur: t('ui.err.project_stopped', { folder: nomDossier(vueDossier) }),
  };
}
let sondeEnCours = false, sondeEchecs = 0;
async function sonder() {
  if (sondeEnCours) return;
  sondeEnCours = true;
  const encore = vueGardee();
  const t0 = performance.now();
  try {
    const [etat, mcp] = await Promise.all([api('etat'), fetchMcpLatest()]);
    sondeEchecs = 0;
    majHealthUI('ok', performance.now() - t0);
    afficherEtat(etat);
    if (mcp) afficherMcp(mcp);
  } catch {
    sondeEchecs++;
    majHealthUI(sondeEchecs === 1 ? 'warn' : 'err');
    $('#connexion').hidden = false;
  }
  finally {
    sondeEnCours = false;
    if (!encore()) sonder();   // the project changed meanwhile: its own call was skipped, ask again for it
  }
}

// ---- Live view: sleek animated strip + bridge during AI thinking phase ----
const ICONES = { read_file: '📖', read_files: '📚', write_file: '✍️', write_files: '✍️', edit_file: '✏️', search_files: '🔎', find_files: '🧭', list_directory: '📂', batch: '⚡', batch_read: '⚡', execute_command: '⌨️', start_job: '🚀', interact_job: '⌨️', run_task: '▶️', git_commit: '📦', git_push: '☁️', git_status: '🌿', git_diff: '🌿', fetch_url: '🌐', delete_path: '🗑️', move_path: '🚚', undo_change: '↩️' };
const vus = new Set();
let enReflexion = false, reflexionDebut = 0, reflexionMaxMs = 12000, reflexionTic = null;
let derniereAction = { type: '', cible: '' }, etaitActifLive = false, directVu = false;

function texteReflexion(etape = 0) {
  const nom = derniereAction.cible ? derniereAction.cible.split('/').pop() : '';
  const cycle = [];
  if (derniereAction.type === 'lu' && nom) cycle.push(t('ui.studio.think_read', { file: nom }));
  else if (derniereAction.type === 'ecrit' && nom) cycle.push(t('ui.studio.think_edit', { file: nom }));
  else if (derniereAction.type === 'cmd') cycle.push(t('ui.studio.think_cmd'));
  cycle.push(t('ui.studio.think_scan'), t('ui.studio.think_plan'));
  return cycle[etape % cycle.length];
}
function nettoyerScan() {
  for (const el of document.querySelectorAll('#ed-code .ligne-scan')) el.classList.remove('ligne-scan');
}
function majReflexionUI() {
  if (!enReflexion) return;
  const ecoule = Date.now() - reflexionDebut;
  if (ecoule >= reflexionMaxMs) { arreterReflexion(true); return; }
  const sec = Math.max(1, Math.floor(ecoule / 1000));
  const msg = texteReflexion(Math.floor(sec / 4));
  $('#live-texte').textContent = t('ui.studio.status_thinking', { sec });
  const z = $('#mcp-direct');
  let pill = z.querySelector('.agent.reflexion');
  if (!pill) {
    pill = document.createElement('div');
    pill.className = 'agent reflexion';
    pill.innerHTML = '<span class="ico">✦</span><span class="agent-txt"><b></b><small></small></span>';
    z.prepend(pill);
  }
  pill.querySelector('b').textContent = `${t('ui.studio.think_badge')} · ${sec}s`;
  pill.querySelector('small').textContent = msg;
  z.dataset.vide = '';
}
function demarrerReflexion(type = derniereAction.type) {
  if (!dernierMcp || !dernierMcp.enMarche || vueMultiActive) return;
  // Honest mid-turn pause indicator: calm breathing cursor anchored near the last touched element.
  const duree = type === 'lu' ? 12000 : type === 'ecrit' ? 5000 : 0;
  if (!duree) { reposerCurseur(); return; }
  reflexionMaxMs = duree;
  if (enReflexion) { reflexionDebut = Date.now(); majReflexionUI(); return; }
  enReflexion = true;
  reflexionDebut = Date.now();
  $('#zone-studio').classList.add('pense');
  $('#badge-studio').hidden = false;
  const sid = derniereAction.sessionId || '';
  setCurseurMode(sid, 'think');
  setCurseurClasse(sid, 'pense', true);
  const ancre = $('#ed-code .ligne-ecrite, #ed-code .ligne-lue') || $('#terminal .term-bloc:last-child');
  if (ancre && voirCurseur && ANIME && ongletActuel === 'studio') {
    deplacerCurseurVers(ancre, texteReflexion(0), false, true, sid, 0.28, true, false, 'think');
  }
  majReflexionUI();
  clearInterval(reflexionTic);
  reflexionTic = setInterval(() => { if (!document.hidden) majReflexionUI(); }, 1000);
}
function arreterReflexion(reposer = false) {
  enReflexion = false;
  clearInterval(reflexionTic); reflexionTic = null;
  $('#zone-studio').classList.remove('pense');
  for (const cur of curseursAgents.values()) cur.classList.remove('pense');
  nettoyerScan();
  const z = $('#mcp-direct');
  if (z) {
    z.querySelectorAll('.agent.reflexion').forEach(e => e.remove());
    if (!z.children.length) z.dataset.vide = t('ui.studio.waiting');
  }
  if (reposer) {
    majStatutLive(false);
    reposerCurseur();
  }
}

function formaterMs(ms) {
  const n = Math.max(0, Number(ms) || 0);
  return n >= 1000 ? `${(n / 1000).toFixed(1)}s` : `${Math.round(n)}ms`;
}
function categorieOutil(outil) {
  if (/^(execute_command|start_job|stop_job|list_jobs|job_status|interact_job|run_task)$/.test(outil)) return 'cmd';
  if (/^git_/.test(outil)) return 'git';
  if (/^(write_file|write_files|edit_file|move_path|delete_path|undo_change|batch)$/.test(outil)) return 'write';
  if (/^fetch_url$/.test(outil)) return 'net';
  return 'read';
}
const activeStartTimes = new Map();
function cleAppelActif(a) {
  return a.id != null ? `id:${a.id}` : `${a.sessionId || ''}:${a.outil}:${a.cible || ''}`;
}
function debutAppelMs(a, key) {
  if (activeStartTimes.has(key)) return activeStartTimes.get(key);
  const parsed = a.debut ? Date.parse(a.debut) : NaN;
  const now = Date.now();
  const t0 = !isNaN(parsed) && parsed <= now + 2000 ? parsed : now;
  activeStartTimes.set(key, t0);
  return t0;
}
function formaterChronoActif(t0) {
  const sec = Math.max(0.1, (Date.now() - t0) / 1000);
  return `${sec.toFixed(1)}s`;
}
let idleChronoEvalTick = 0;
function majChronosDirect() {
  if (document.hidden) return;
  const nowMs = Date.now();
  const chronoEl = $('#live-chrono');
  if (chronoEl && !chronoEl.hidden) {
    const startTs = vueMultiActive ? multiLiveStartedAt : soloLiveStartedAt;
    if (startTs > 0) {
      const txt = formaterChronoActif(startTs);
      if (chronoEl.textContent !== txt) chronoEl.textContent = txt;
    }
  }
  // Live inactivity ticker for Solo header, Multi tiles, and session cards
  const liveStatut = $('#live-statut');
  if (!vueMultiActive && liveStatut && liveStatut.dataset.idleSince) {
    const idleSec = Math.max(0, Math.floor((nowMs - Number(liveStatut.dataset.idleSince)) / 1000));
    const liveTxt = $('#live-texte');
    const nextTxt = idleSec >= 5 ? t('ui.studio.status_idle_since', { dur: formaterDureeCompacte(idleSec) }) : t('ui.studio.status_idle');
    if (liveTxt && liveTxt.textContent !== nextTxt) liveTxt.textContent = nextTxt;
    liveStatut.classList.toggle('inactif-alerte', agentIdleAlertMin > 0 && idleSec >= agentIdleAlertMin * 60);
  }
  for (const el of document.querySelectorAll('.multi-tile-status[data-idle-since]')) {
    const idleSec = Math.max(0, Math.floor((nowMs - Number(el.dataset.idleSince)) / 1000));
    const isWarn = agentIdleAlertMin > 0 && idleSec >= agentIdleAlertMin * 60;
    const nextTxt = t('ui.studio.status_idle_since', { dur: formaterDureeCompacte(idleSec) });
    if (el.textContent !== nextTxt) el.textContent = nextTxt;
    el.classList.toggle('idle-warn', isWarn);
    el.classList.toggle('idle', !isWarn);
  }
  for (const el of document.querySelectorAll('.sess-card-idle[data-idle-since]')) {
    const idleSec = Math.max(0, Math.floor((nowMs - Number(el.dataset.idleSince)) / 1000));
    const nextTxt = formaterIdleSession(idleSec);
    if (el.textContent !== nextTxt) el.textContent = nextTxt;
    el.classList.toggle('warn', agentIdleAlertMin > 0 && idleSec >= agentIdleAlertMin * 60);
  }
  idleChronoEvalTick++;
  if (idleChronoEvalTick % 5 === 0 && agentIdleAlertMin > 0 && typeof evaluerAlertesBlocage === 'function' && dernierMcp && dernierMcp.enMarche) {
    evaluerAlertesBlocage(dernierMcp);
  }
  if (!activeStartTimes.size) return;
  for (const el of document.querySelectorAll('#mcp-direct .agent.actif[data-call-key]')) {
    const t0 = activeStartTimes.get(el.dataset.callKey);
    const sp = el.querySelector('.agent-chrono');
    if (t0 && sp) {
      const txt = formaterChronoActif(t0);
      if (sp.textContent !== txt) sp.textContent = txt;
    }
  }
  for (const el of document.querySelectorAll('.multi-tile-direct .multi-pill.actif[data-call-key]')) {
    const t0 = activeStartTimes.get(el.dataset.callKey);
    const sp = el.querySelector('.multi-ms');
    if (t0 && sp) {
      const txt = formaterChronoActif(t0);
      if (sp.textContent !== txt) sp.textContent = txt;
    }
  }
  for (const el of document.querySelectorAll('.multi-tile-status.actif[data-call-key]')) {
    const t0 = activeStartTimes.get(el.dataset.callKey);
    const baseTxt = el.dataset.baseTxt || '';
    if (t0 && baseTxt) {
      const txt = `${baseTxt} · ${formaterChronoActif(t0)}`;
      if (el.textContent !== txt) el.textContent = txt;
      const tile = el.closest('.multi-tile');
      const fill = tile && tile.querySelector('.multi-ed-progress:not([hidden]) span');
      if (fill && !tile.dataset.animProgress) {
        const pct = Math.min(0.94, 0.22 + ((Date.now() - t0) / 8000) * 0.72);
        fill.style.transform = `scaleX(${pct.toFixed(2)})`;
      }
    }
  }
  for (const el of document.querySelectorAll('.term-bloc.en-cours[data-live-cmd-key]:not([data-finishing])')) {
    const t0 = activeStartTimes.get(el.dataset.liveCmdKey);
    const sp = el.querySelector('.term-chrono');
    if (t0 && sp) {
      const txt = formaterChronoActif(t0);
      if (sp.textContent !== txt) sp.textContent = txt;
    }
  }
}
setInterval(() => { if (!document.hidden && (document.hasFocus ? document.hasFocus() : true)) majChronosDirect(); }, 1000);

function carte(a, cls, multiSess = false, callKey = '') {
  const cat = categorieOutil(a.outil);
  const d = document.createElement('div'); d.className = `agent ${cls} op-${cat}`;
  if (a.id != null) d.dataset.callId = String(a.id);
  if (callKey) d.dataset.callKey = callKey;
  const sess = (multiSess && a.sessionId) ? infoSession(a.sessionId) : null;
  if (sess) {
    d.classList.add('avec-sess');
    d.style.setProperty('--sess-c', sess.couleur);
  }
  const sessHtml = sess ? badgeSessionHtml(a.sessionId) : '';
  let badgeTemps = '';
  if (cls === 'actif') {
    const key = callKey || cleAppelActif(a);
    const t0 = debutAppelMs(a, key);
    badgeTemps = `<span class="agent-ms"><span class="agent-live-dot"></span><span class="agent-chrono">${formaterChronoActif(t0)}</span></span>`;
  } else if (typeof a.ms === 'number') {
    const etatIco = cls === 'rate' ? '✗ ' : '✓ ';
    badgeTemps = `<span class="agent-ms">${etatIco}${formaterMs(a.ms)}</span>`;
  }
  const titreComplet = `${a.outil}${a.cible ? ' — ' + a.cible : ''}${typeof a.ms === 'number' ? ` (${formaterMs(a.ms)})` : ''}`;
  d.title = titreComplet;
  d.innerHTML = `<span class="ico">${ICONES[a.outil] || '🤖'}</span>${sessHtml}<span class="agent-txt"><b></b><small></small></span>${badgeTemps}`;
  d.querySelector('b').textContent = a.outil; d.querySelector('small').textContent = a.cible || '';
  const cheminCible = String(a.cible || '').replace(/:\d+(?:-\d+|\+)?$/, '').replace(/\s+\(\d+\s+(?:ln|edits)\)$/, '');
  if (cheminCible && fichiersTouches.has(cheminCible)) {
    d.classList.add('cliquable');
    d.addEventListener('click', () => {
      const info = fichiersTouches.get(cheminCible);
      if (!info) return;
      suivreDirect = ordreOngletsEd[0] === info.chemin;
      majBoutonSuivre();
      afficherFichierEditeur(info, false);
    });
  }
  return d;
}
let soloLiveStartedAt = 0;
let multiLiveStartedAt = 0;
let lastPlanSig = '';
let dernierPlanData = null;
let planFiltreActif = 'all';
let planPopInteractif = false;

function formaterAgePlan(updatedAt) {
  if (!updatedAt) return '';
  const ts = Date.parse(updatedAt);
  if (!Number.isFinite(ts)) return '';
  const sec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
  if (sec < 60) return `${sec}s`;
  const min = Math.floor(sec / 60);
  if (min < 60) return `${min}m`;
  return `${Math.floor(min / 60)}h`;
}

function trouverFichierPourEtape(step) {
  if (!step || !fichiersTouches.size) return '';
  const txt = `${step.title || ''} ${step.note || ''}`.toLowerCase();
  if (!txt.trim()) return '';
  for (const chemin of fichiersTouches.keys()) {
    const lower = chemin.toLowerCase();
    const base = lower.split('/').pop() || '';
    if ((lower.length >= 3 && txt.includes(lower)) || (base.length >= 3 && txt.includes(base))) {
      return chemin;
    }
  }
  return '';
}

function formaterPlanMarkdown(plan) {
  if (!plan) return '';
  const lines = [];
  const goals = Array.isArray(plan.goals) ? plan.goals.map(g => String(g || '').trim()).filter(Boolean) : [];
  if (goals.length) lines.push(`# ${goals[0]}`);
  const done = Number(plan.doneSteps || 0);
  const total = Number(plan.totalSteps || 0);
  lines.push(t('ui.studio.plan_progress_md', { done, total }));
  const markMap = { done: '[x]', in_progress: '[~]', blocked: '[!]', pending: '[ ]' };
  const steps = Array.isArray(plan.steps) ? plan.steps : [];
  for (const s of steps) {
    const m = markMap[String(s.status || 'pending')] || '[ ]';
    const note = String(s.note || '').trim();
    lines.push(`- ${m} ${s.title || s.id || ''}${note ? ` — ${note}` : ''}`);
  }
  return lines.join('\n');
}

// `position: fixed` counts from the nearest contained ancestor (.zone-studio, .carte), not from the window: measure that origin.
function origineFixe(pop) {
  const sonde = document.createElement('i');
  sonde.style.cssText = 'position:fixed;left:0;top:0;width:0;height:0';
  pop.before(sonde);
  const r = sonde.getBoundingClientRect();
  sonde.remove();
  return r;
}
function positionnerPlanPop() {
  const pop = $('#live-plan-pop');
  const pill = $('#live-plan-pill');
  if (!pop || !pill || pop.hidden) return;
  const r = pill.getBoundingClientRect();
  const maxW = Math.min(390, Math.max(260, window.innerWidth - 16));
  pop.style.maxWidth = `${maxW}px`;
  const popW = Math.min(maxW, pop.offsetWidth || 340);
  const left = Math.max(8, Math.min(window.innerWidth - popW - 8, r.left));
  const top = Math.min(window.innerHeight - 80, r.bottom + 6);
  const o = origineFixe(pop);
  pop.style.left = `${Math.round(left - o.left)}px`;
  pop.style.top = `${Math.round(top - o.top)}px`;
}

function rendrePopoverPlan(plan) {
  const pop = $('#live-plan-pop');
  if (!pop || !plan) return;
  const goals = Array.isArray(plan.goals) ? plan.goals.map(g => String(g || '').trim()).filter(Boolean) : [];
  const steps = Array.isArray(plan.steps) ? plan.steps.filter(s => s && (String(s.title || '').trim() || String(s.id || '').trim())) : [];
  const done = Number(plan.doneSteps || 0);
  const total = Number(plan.totalSteps || steps.length || 0);
  const inProg = Number(plan.inProgressSteps || 0);
  const blocked = Number(plan.blockedSteps || 0);
  const pending = Math.max(0, Number(plan.pendingSteps != null ? plan.pendingSteps : (total - done - inProg - blocked)));
  const pct = total > 0 ? Math.round((done / total) * 100) : 0;

  const frag = document.createDocumentFragment();

  const head = document.createElement('div');
  head.className = 'plan-pop-head';
  const headTop = document.createElement('div');
  headTop.className = 'plan-pop-head-top';
  const goalEl = document.createElement('div');
  goalEl.className = 'plan-pop-goal';
  goalEl.textContent = goals[0] || t('ui.studio.plan_progress', { done, total });
  const pctEl = document.createElement('span');
  pctEl.className = 'plan-pop-pct';
  pctEl.textContent = `${done}/${total} (${pct}%)`;
  headTop.append(goalEl, pctEl);
  head.append(headTop);

  if (goals.length > 1) {
    for (let i = 1; i < goals.length; i++) {
      const subGoal = document.createElement('div');
      subGoal.className = 'plan-pop-subgoal';
      subGoal.textContent = goals[i];
      head.append(subGoal);
    }
  }

  const barWrap = document.createElement('div');
  barWrap.className = 'plan-pop-progress';
  const barFill = document.createElement('span');
  barFill.style.width = `${pct}%`;
  barWrap.append(barFill);
  head.append(barWrap);

  const statsRow = document.createElement('div');
  statsRow.className = 'plan-pop-stats';
  const addStat = (cls, ico, count, lbl) => {
    if (!count) return;
    const sp = document.createElement('span');
    sp.className = `plan-stat-chip ${cls}`;
    sp.textContent = `${ico} ${count} ${lbl}`;
    statsRow.append(sp);
  };
  addStat('in_progress', '▶', inProg, t('ui.studio.plan_status_in_progress'));
  addStat('blocked', '!', blocked, t('ui.studio.plan_status_blocked'));
  addStat('pending', '○', pending, t('ui.studio.plan_status_pending'));
  addStat('done', '✓', done, t('ui.studio.plan_status_done'));
  const age = formaterAgePlan(plan.updatedAt);
  if (age) {
    const upd = document.createElement('span');
    upd.className = 'plan-pop-updated';
    upd.textContent = t('ui.studio.plan_updated', { time: age });
    statsRow.append(upd);
  }
  if (statsRow.childElementCount) head.append(statsRow);
  frag.append(head);

  if (steps.length > 0) {
    const toolbar = document.createElement('div');
    toolbar.className = 'plan-pop-toolbar';
    const filters = document.createElement('div');
    filters.className = 'seg-group plan-pop-filters';
    filters.setAttribute('role', 'group');
    for (const fKey of ['all', 'remaining', 'done']) {
      const fb = document.createElement('button');
      fb.type = 'button';
      fb.className = 'mini-btn seg-btn';
      fb.dataset.planFilter = fKey;
      fb.setAttribute('aria-pressed', String(planFiltreActif === fKey));
      fb.textContent = t(`ui.studio.plan_filter_${fKey}`);
      fb.addEventListener('click', ev => {
        ev.stopPropagation();
        planFiltreActif = fKey;
        rendrePopoverPlan(dernierPlanData);
        positionnerPlanPop();
      });
      filters.append(fb);
    }

    const actions = document.createElement('div');
    actions.className = 'plan-pop-actions';
    const hasActive = steps.some(s => s.status === 'in_progress' || s.status === 'blocked' || s.status === 'pending');
    if (hasActive) {
      const btnFocus = document.createElement('button');
      btnFocus.type = 'button';
      btnFocus.className = 'mini-btn';
      btnFocus.id = 'plan-focus-active';
      btnFocus.textContent = t('ui.studio.plan_focus_active');
      btnFocus.dataset.tooltip = t('ui.studio.plan_focus_active_title');
      btnFocus.addEventListener('click', ev => {
        ev.stopPropagation();
        if (planFiltreActif === 'done') {
          planFiltreActif = 'all';
          rendrePopoverPlan(dernierPlanData);
        }
        const target = pop.querySelector('.plan-step-row.in_progress, .plan-step-row.blocked, .plan-step-row.pending');
        if (target) {
          target.scrollIntoView({ block: 'nearest', behavior: ANIME ? 'smooth' : 'auto' });
          target.classList.remove('plan-step-pulse');
          void target.offsetWidth;
          target.classList.add('plan-step-pulse');
        }
      });
      actions.append(btnFocus);
    }
    const btnCopy = document.createElement('button');
    btnCopy.type = 'button';
    btnCopy.className = 'mini-btn';
    btnCopy.id = 'plan-copy-md';
    btnCopy.textContent = t('ui.studio.plan_copy_md');
    btnCopy.dataset.tooltip = t('ui.studio.plan_copy_md_title');
    btnCopy.addEventListener('click', async ev => {
      ev.stopPropagation();
      const md = formaterPlanMarkdown(dernierPlanData);
      try {
        await navigator.clipboard.writeText(md);
        toast(t('ui.studio.plan_copied'));
      } catch {
        toast(t('ui.studio.copy_failed'), true);
      }
    });
    actions.append(btnCopy);

    toolbar.append(filters, actions);
    frag.append(toolbar);

    const list = document.createElement('div');
    list.className = 'plan-steps-list';
    const filtered = steps.filter(s => {
      const st = String(s.status || 'pending');
      if (planFiltreActif === 'done') return st === 'done';
      if (planFiltreActif === 'remaining') return st !== 'done';
      return true;
    });
    if (!filtered.length) {
      const empty = document.createElement('div');
      empty.className = 'plan-pop-empty';
      empty.textContent = t('ui.studio.plan_empty_filter');
      list.append(empty);
    } else {
      const icoMap = { done: '✓', in_progress: '▶', blocked: '!', pending: '○' };
      const lblMap = {
        done: t('ui.studio.plan_status_done'),
        in_progress: t('ui.studio.plan_status_in_progress'),
        blocked: t('ui.studio.plan_status_blocked'),
        pending: t('ui.studio.plan_status_pending'),
      };
      for (const s of filtered) {
        const stName = String(s.status || 'pending');
        const row = document.createElement('div');
        row.className = `plan-step-row ${stName}`;
        if (s.id) row.dataset.stepId = String(s.id);
        const ico = Object.assign(document.createElement('span'), { className: 'plan-step-ico', textContent: icoMap[stName] || '○' });
        const body = document.createElement('div');
        body.className = 'plan-step-body';
        const topLine = document.createElement('div');
        topLine.className = 'plan-step-top';
        const titleEl = Object.assign(document.createElement('span'), { className: 'plan-step-title', textContent: s.title || s.id || '' });
        const statusEl = Object.assign(document.createElement('span'), { className: `plan-step-badge ${stName}`, textContent: lblMap[stName] || stName });
        topLine.append(titleEl, statusEl);
        body.append(topLine);
        const noteTxt = String(s.note || '').trim();
        if (noteTxt) {
          body.append(Object.assign(document.createElement('div'), { className: 'plan-step-note', textContent: noteTxt }));
        }
        const matchedFile = trouverFichierPourEtape(s);
        if (matchedFile) {
          const linkBtn = document.createElement('button');
          linkBtn.type = 'button';
          linkBtn.className = 'mini-btn plan-step-link';
          linkBtn.textContent = matchedFile.split('/').pop();
          linkBtn.dataset.tooltip = t('ui.studio.plan_open_file_title', { file: matchedFile });
          linkBtn.addEventListener('click', ev => {
            ev.stopPropagation();
            ouvrirFichierParChemin(matchedFile);
            pop.hidden = true;
            $('#live-plan-pill')?.setAttribute('aria-expanded', 'false');
          });
          body.append(linkBtn);
        }
        row.append(ico, body);
        list.append(row);
      }
    }
    frag.append(list);
  }
  pop.replaceChildren(frag);
}

function majPlanStudio(plan) {
  const wrap = $('#live-plan-wrap');
  const pill = $('#live-plan-pill');
  const txtEl = $('#live-plan-txt');
  const fillEl = $('#live-plan-fill');
  const chevEl = $('#live-plan-chev');
  const pop = $('#live-plan-pop');
  if (!wrap || !pill) return;
  const hasPlan = !vueMultiActive && Boolean(plan && plan.hasPlan && Number(plan.totalSteps || 0) > 0);
  if (!hasPlan) {
    wrap.hidden = true;
    dernierPlanData = null;
    planPopInteractif = false;
    if (pop) { pop.hidden = true; pop.replaceChildren(); }
    pill.disabled = true;
    pill.classList.add('statique');
    pill.setAttribute('aria-expanded', 'false');
    lastPlanSig = '';
    return;
  }
  wrap.hidden = false;
  dernierPlanData = plan;
  const done = Number(plan.doneSteps || 0);
  const total = Number(plan.totalSteps || 0);
  const pct = total > 0 ? Math.round((done / total) * 100) : 0;
  const inProg = Number(plan.inProgressSteps || 0) > 0;
  const blocked = Number(plan.blockedSteps || 0) > 0;
  const complete = total > 0 && done >= total;
  const nextTitle = String(plan.nextStepTitle || '').trim();
  const baseLbl = t('ui.studio.plan_progress', { done, total });
  const label = nextTitle && !complete ? `${baseLbl} · ${nextTitle.slice(0, 34)}` : baseLbl;
  if (txtEl && txtEl.textContent !== label) txtEl.textContent = label;
  if (fillEl) fillEl.style.width = `${pct}%`;
  const hasLiveCalls = Boolean(dernierMcp && Array.isArray(dernierMcp.enCours) && dernierMcp.enCours.length > 0);
  pill.classList.toggle('plan-actif', inProg && !complete && hasLiveCalls);
  pill.classList.toggle('plan-bloque', blocked && !complete);
  pill.classList.toggle('complet', complete);

  const goals = Array.isArray(plan.goals) ? plan.goals.map(g => String(g || '').trim()).filter(Boolean) : [];
  const steps = Array.isArray(plan.steps) ? plan.steps.filter(s => s && (String(s.title || '').trim() || String(s.id || '').trim())) : [];
  const hasDetails = goals.length > 0 || steps.length > 0;
  planPopInteractif = hasDetails;
  pill.disabled = !hasDetails;
  pill.classList.toggle('statique', !hasDetails);
  if (chevEl) chevEl.hidden = !hasDetails;
  if (hasDetails) {
    pill.setAttribute('aria-haspopup', 'dialog');
    const tip = goals.length ? `${goals[0]} (${done}/${total} · ${pct}%)` : `${baseLbl} (${pct}%)`;
    pill.dataset.tooltip = tip;
    pill.removeAttribute('title');
  } else {
    pill.removeAttribute('aria-haspopup');
    pill.setAttribute('aria-expanded', 'false');
    pill.dataset.tooltip = t('ui.studio.plan_pill_empty_title');
    pill.removeAttribute('title');
    if (pop) { pop.hidden = true; pop.replaceChildren(); }
    lastPlanSig = '';
    return;
  }

  if (pop) {
    const sig = `${done}/${total}|${inProg}|${blocked}|${plan.updatedAt || ''}|${goals.join(';')}|${steps.map(s => `${s.id}:${s.status}:${s.title}:${s.note || ''}`).join('|')}`;
    if (sig !== lastPlanSig) {
      lastPlanSig = sig;
      rendrePopoverPlan(plan);
      if (!pop.hidden) positionnerPlanPop();
    }
  }
}

$('#live-plan-pill')?.addEventListener('click', ev => {
  ev.stopPropagation();
  const pop = $('#live-plan-pop');
  const btn = $('#live-plan-pill');
  if (!pop || !btn || !planPopInteractif || btn.disabled) return;
  const open = pop.hidden;
  if (open) fermerTousMenus('plan');
  pop.hidden = !open;
  btn.setAttribute('aria-expanded', String(open));
  if (open) {
    rendrePopoverPlan(dernierPlanData);
    requestAnimationFrame(positionnerPlanPop);
  }
});
window.addEventListener('resize', () => { if ($('#live-plan-pop') && !$('#live-plan-pop').hidden) positionnerPlanPop(); });
document.addEventListener('click', ev => {
  const pop = $('#live-plan-pop');
  const wrap = $('#live-plan-wrap');
  if (pop && !pop.hidden && wrap && !wrap.contains(ev.target)) {
    pop.hidden = true;
    $('#live-plan-pill')?.setAttribute('aria-expanded', 'false');
  }
  if (!ev.target.closest('.multi-tile-plan, .multi-tile-plan-pop')) {
    if (typeof fermerPlansTuilesMulti === 'function') fermerPlansTuilesMulti(0);
  }
});
function majStatutLive(actif, agentsActifs = [], actionType = '') {
  if (vueMultiActive) return;
  if (actif) {
    if (!soloLiveStartedAt) soloLiveStartedAt = Date.now();
  } else {
    soloLiveStartedAt = 0;
  }
  const multi = agentsActifs.length >= 2;
  $('#zone-studio').classList.toggle('travaille', actif);
  $('#zone-studio').classList.toggle('multi-actif', multi);
  if (actif) arreterReflexion(false);
  else if (enReflexion) {
    const inactCheck = obtenirInactiviteMcp(dernierMcp);
    const maxRefSec = Math.max(15, Math.ceil((reflexionMaxMs || 12000) / 1000));
    if (inactCheck && inactCheck.idleSec >= maxRefSec) arreterReflexion(false);
  }
  $('#badge-studio').hidden = !(actif || enReflexion);
  const chronoEl = $('#live-chrono');
  if (chronoEl) {
    if (actif && soloLiveStartedAt > 0) {
      chronoEl.hidden = false;
      chronoEl.textContent = formaterChronoActif(soloLiveStartedAt);
    } else {
      chronoEl.hidden = true;
      chronoEl.textContent = '';
    }
  }
  const agentsPill = $('#barre-agents-pill');
  if (agentsPill) {
    const allSess = [...sessionMetaMap.values()];
    const activeCount = agentsActifs.length || (actif ? 1 : 0);
    const showMultiConnected = allSess.length >= 2;
    agentsPill.hidden = !showMultiConnected;
    agentsPill.classList.toggle('au-travail', activeCount > 0);
    agentsPill.classList.toggle('multi-sess', showMultiConnected);
    if (!agentsPill.hidden) {
      const countTxt = activeCount > 0 && activeCount < allSess.length
        ? `${activeCount}/${allSess.length}`
        : String(allSess.length);
      const nextSig = `${countTxt}:${activeCount > 0 ? 1 : 0}`;
      if (agentsPill.dataset.sig !== nextSig) {
        agentsPill.dataset.sig = nextSig;
        agentsPill.innerHTML = `${GEAR_SVG_HTML}<span class="barre-agents-count">${echappeHtml(countTxt)}</span>`;
      }
      agentsPill.title = allSess.map(s => {
        const act = s.activeTool ? `${s.activeTool}${s.activeTarget ? ' · ' + s.activeTarget : ''}` : (s.lastTool ? `${s.lastTool}${s.lastTarget ? ' · ' + s.lastTarget : ''}` : t('ui.studio.calls_count', { count: s.calls }));
        return `${s.label} — ${act}`;
      }).join('\n');
    } else if (agentsPill.dataset.sig) {
      agentsPill.dataset.sig = '';
    }
    if (typeof ajusterModeInstancesBarre === 'function') requestAnimationFrame(ajusterModeInstancesBarre);
  }
  const dots = $('#live-agents-dots');
  if (dots) {
    const sigDots = multi ? agentsActifs.join(',') : '';
    if (dots.dataset.sig !== sigDots) {
      dots.dataset.sig = sigDots;
      if (multi) {
        dots.replaceChildren(...agentsActifs.map(id => {
          const s = infoSession(id);
          const dot = Object.assign(document.createElement('span'), { className: 'live-agent-dot', title: s ? s.label : 'Agent' });
          if (s) dot.style.setProperty('--agent-c', s.couleur);
          return dot;
        }));
      } else dots.replaceChildren();
    }
  }
  const liveStatutEl = $('#live-statut');
  if (!enReflexion) {
    const actKey = actionType === 'read' ? 'ui.studio.status_reading'
      : actionType === 'write' ? 'ui.studio.status_editing'
      : actionType === 'cmd' ? 'ui.studio.status_running'
      : 'ui.studio.status_working';
    if (multi) {
      if (liveStatutEl) { delete liveStatutEl.dataset.idleSince; liveStatutEl.classList.remove('inactif-alerte'); }
      $('#live-texte').textContent = t('ui.studio.status_multi', { count: agentsActifs.length });
    } else if (actif) {
      if (liveStatutEl) { delete liveStatutEl.dataset.idleSince; liveStatutEl.classList.remove('inactif-alerte'); }
      $('#live-texte').textContent = t(actKey);
    } else {
      const inact = obtenirInactiviteMcp(dernierMcp);
      if (inact && inact.idleSec >= 5) {
        if (liveStatutEl) {
          liveStatutEl.dataset.idleSince = String(inact.sinceMs);
          liveStatutEl.classList.toggle('inactif-alerte', agentIdleAlertMin > 0 && inact.idleSec >= agentIdleAlertMin * 60);
        }
        $('#live-texte').textContent = t('ui.studio.status_idle_since', { dur: formaterDureeCompacte(inact.idleSec) });
      } else {
        if (liveStatutEl) { delete liveStatutEl.dataset.idleSince; liveStatutEl.classList.remove('inactif-alerte'); }
        $('#live-texte').textContent = t('ui.studio.status_idle');
      }
    }
  } else if (liveStatutEl) {
    delete liveStatutEl.dataset.idleSince;
    liveStatutEl.classList.remove('inactif-alerte');
  }
}
function synchroniserTerminalActif(enCours) {
  const term = $('#terminal');
  if (!term) return;
  const cmdsActives = enCours.filter(a => /^(execute_command|start_job|run_task)$/.test(a.outil));
  const cles = new Map();
  for (const a of cmdsActives) {
    const k = cleAppelActif(a);
    cles.set(k, a);
  }
  for (const bloc of term.querySelectorAll('.term-bloc.en-cours[data-live-cmd-key]')) {
    const k = bloc.dataset.liveCmdKey;
    if (!cles.has(k)) {
      // Keep block briefly so the imminent scene "cmd" event converts it in-place without flicker
      if (!bloc.dataset.finishing) {
        bloc.dataset.finishing = '1';
        setTimeout(() => { if (bloc.isConnected && bloc.classList.contains('en-cours') && bloc.dataset.finishing === '1') bloc.remove(); }, 1500);
      }
    } else if (bloc.dataset.finishing) {
      delete bloc.dataset.finishing;
    }
  }
  let ajoute = false;
  for (const [k, a] of cles) {
    let bloc = null;
    for (const el of term.querySelectorAll('.term-bloc.en-cours[data-live-cmd-key]')) {
      if (el.dataset.liveCmdKey === k) { bloc = el; break; }
    }
    if (bloc) continue;
    const t0 = debutAppelMs(a, k);
    bloc = Object.assign(document.createElement('div'), { className: 'term-bloc en-cours' });
    bloc.dataset.liveCmdKey = k;
    bloc.dataset.cmdText = String(a.cible || '');
    const entete = Object.assign(document.createElement('div'), { className: 'term-entete' });
    if (a.sessionId && sessionMetaMap.size >= 2) {
      const s = infoSession(a.sessionId);
      const sp = Object.assign(document.createElement('span'), { className: 'sess-tag', textContent: badgeSessionCourt(s), title: s.label });
      sp.style.setProperty('--sess-c', s.couleur);
      entete.append(sp);
    }
    const invite = Object.assign(document.createElement('span'), { className: 'invite', textContent: '$ ' + (a.cible || a.outil) });
    const badgeRun = Object.assign(document.createElement('span'), { className: 'term-badge run', textContent: t('ui.studio.term_badge_running') });
    const chrono = Object.assign(document.createElement('span'), { className: 'term-chrono', textContent: formaterChronoActif(t0) });
    entete.append(invite, badgeRun, chrono);
    bloc.append(entete);
    term.append(bloc);
    pulseElement(bloc, 'term-entree', 250);
    ajoute = true;
  }
  const runPill = $('#term-running-pill');
  if (runPill) {
    runPill.hidden = cles.size === 0;
    if (cles.size > 0) runPill.textContent = t('ui.studio.term_running', { count: cles.size });
  }
  if (ajoute) term.scrollTop = term.scrollHeight;
}

function afficherDirect(m) {
  const z = $('#mcp-direct');
  const enCours = m.enCours || [];
  const idsActifs = [...new Set([
    ...enCours.map(a => a.sessionId).filter(Boolean),
    ...(m.sessions || []).filter(s => s.active > 0).map(s => s.id)
  ])];
  const multiSess = idsActifs.length >= 2 || (m.sessions || []).filter(s => s.calls > 0).length >= 2;
  // While a batch is running and already expanded into child calls, keep child calls prominent and show batch only if no children are active yet.
  const enCoursEnfants = enCours.filter(a => !a.isBatch);
  const enCoursAffiches = enCoursEnfants.length ? enCoursEnfants : enCours;
  const clesActives = new Set();
  const entreesActives = enCoursAffiches.map(a => {
    const k = cleAppelActif(a);
    clesActives.add(k);
    debutAppelMs(a, k);
    return { a, k };
  });
  for (const k of [...activeStartTimes.keys()]) {
    if (!k.startsWith('p:') && !clesActives.has(k)) activeStartTimes.delete(k);
  }
  const brutsNeufs = (m.derniers || []).filter(a => {
    const k = a.id != null ? `id:${a.id}` : `${a.heure}|${a.outil}|${a.cible}|${a.ms}`;
    if (vus.has(k)) return false;
    vus.add(k);
    if (vus.size > 500) vus.delete(vus.values().next().value);
    return true;
  });
  const aDesEnfants = brutsNeufs.some(a => !a.isBatch);
  const neufs = (aDesEnfants ? brutsNeufs.filter(a => !a.isBatch) : brutsNeufs).slice(0, 6);
  const premierPoll = !directVu;
  directVu = true;
  if (neufs.length && !premierPoll) {
    const dern = neufs[0];
    const tp = /read|search|find|list|git_status|git_diff|file_info/.test(dern.outil) ? 'lu' : /command|job/.test(dern.outil) ? 'cmd' : 'ecrit';
    derniereAction = { type: tp, cible: dern.cible || '', sessionId: dern.sessionId || '' };
  }
  const cartesNeuves = neufs.map(a => carte(a, a.ok ? 'fini' : 'rate', multiSess));

  // Reconcile active pills in-place by call key so running commands & timers never re-animate or spam
  const existants = new Map();
  for (const el of [...z.querySelectorAll('.agent.actif')]) {
    const k = el.dataset.callKey || '';
    if (!k || !clesActives.has(k)) el.remove();
    else existants.set(k, el);
  }
  const nouveauxActifs = [];
  for (const { a, k } of entreesActives) {
    if (!existants.has(k)) nouveauxActifs.push(carte(a, 'actif', multiSess, k));
  }
  if (nouveauxActifs.length) z.prepend(...nouveauxActifs);
  if (cartesNeuves.length) {
    const apresActifs = [...z.querySelectorAll('.agent.actif')].at(-1);
    if (apresActifs) apresActifs.after(...cartesNeuves);
    else z.prepend(...cartesNeuves);
    z.scrollLeft = 0;
  }
  while (z.children.length > 7) z.lastChild.remove();
  synchroniserTerminalActif(enCoursAffiches);
  synchroniserCurseursActifs(enCoursAffiches);
  const enEdition = enCoursAffiches.some(a => /^(write_file|write_files|edit_file|apply_patch)$/.test(a.outil));
  $('#cadre-editeur')?.classList.toggle('en-edition-live', enEdition);
  const actif = entreesActives.length > 0 || enJeu || idsActifs.length > 0;
  z.classList.toggle('en-action', actif);
  z.classList.toggle('en-reflexion', !actif && enReflexion);
  if (actif) {
    etaitActifLive = true;
    const catAct = enCoursAffiches[0] ? categorieOutil(enCoursAffiches[0].outil) : '';
    majStatutLive(true, idsActifs, catAct);
  } else {
    if (!premierPoll && (etaitActifLive || neufs.length)) { etaitActifLive = false; demarrerReflexion(); }
    majStatutLive(false, [], '');
  }
  z.dataset.vide = z.children.length ? '' : t('ui.studio.waiting');
  return { actif, nouveauxAppels: !premierPoll && neufs.length > 0 };
}

// ---- Tabs, keyboard shortcuts, in-window fullscreen, recording ----
const ORDRE_ONGLETS = ['lancer', 'studio', 'navigateur', 'integrer', 'reglages'];
// Alt+1..5: the numbers people already know did not move when Browser came between two tabs.
const RACCOURCIS_ONGLETS = ['lancer', 'studio', 'integrer', 'reglages', 'navigateur'];
let ongletActuel = document.documentElement.dataset.tab || localStorage.getItem('onglet') || '';
let permRenderDiffere = false;
function fermerMenusCartes(saufPop = null) {
  let aFerme = false;
  for (const pop of document.querySelectorAll('.perm-more-pop:not([hidden])')) {
    if (pop === saufPop) continue;
    pop.hidden = true;
    aFerme = true;
    const wrap = pop.closest('.perm-more-wrap');
    wrap?.querySelector('.perm-more-btn')?.setAttribute('aria-expanded', 'false');
    pop.closest('.perm-card')?.classList.remove('menu-ouvert');
  }
  if (aFerme && permRenderDiffere && !saufPop) {
    permRenderDiffere = false;
    if (dernierMcp) {
      const cont = $('#liste-permanentes');
      if (cont) cont.dataset.sig = '';
      majCartePermanentes(dernierMcp.permanentes || [], dernierMcp.instances || [], dernierMcp.port || 0);
    }
  }
}
function ouvrirSeanceTiroir(ouvert = true) {
  const drawer = $('#studio-seance-drawer');
  const backdrop = $('#studio-seance-backdrop');
  const btn = $('#studio-seance-btn');
  if (!drawer) return;
  const etaitOuvert = !drawer.hidden;
  if (ouvert) {
    fermerTousMenus('seance-drawer');
    if (typeof majTiroirSeance === 'function') majTiroirSeance();
  }
  drawer.hidden = !ouvert;
  if (backdrop) backdrop.hidden = !ouvert;
  btn?.setAttribute('aria-expanded', String(!!ouvert));
  if (ouvert && !etaitOuvert) {
    requestAnimationFrame(() => $('#studio-seance-fermer')?.focus({ preventScroll: true }));
  }
}
function fermerTousMenus(sauf = '') {
  if (sauf !== 'instances' && $('#instances-menu-pop') && !$('#instances-menu-pop').hidden) {
    $('#instances-menu-pop').hidden = true;
    $('#btn-instances-menu')?.setAttribute('aria-expanded', 'false');
  }
  if (sauf !== 'studio' && $('#studio-menu-pop') && !$('#studio-menu-pop').hidden) {
    $('#studio-menu-pop').hidden = true;
    $('#studio-menu-btn')?.setAttribute('aria-expanded', 'false');
  }
  if (sauf !== 'plan' && $('#live-plan-pop') && !$('#live-plan-pop').hidden) {
    $('#live-plan-pop').hidden = true;
    $('#live-plan-pill')?.setAttribute('aria-expanded', 'false');
  }
  const agPop = $('#sessions-pilules .sessions-menu-pop');
  if (sauf !== 'agents' && agPop && !agPop.hidden) {
    agPop.hidden = true;
    $('#sessions-pilules .sessions-menu-btn')?.setAttribute('aria-expanded', 'false');
  }
  if (sauf !== 'perm-more') fermerMenusCartes();
  if (sauf !== 'proj-regles' && $('#proj-regles-pop') && !$('#proj-regles-pop').hidden) {
    $('#proj-regles-pop').hidden = true;
    $('#btn-proj-regles')?.setAttribute('aria-expanded', 'false');
  }
  if (sauf !== 'ui-more') {
    for (const w of document.querySelectorAll('.ui-more-wrap.ouvert')) {
      w.classList.remove('ouvert');
      w.querySelector('.ui-more-btn')?.setAttribute('aria-expanded', 'false');
    }
  }
  if (sauf !== 'seance-drawer' && $('#studio-seance-drawer') && !$('#studio-seance-drawer').hidden) {
    ouvrirSeanceTiroir(false);
  }
  if (sauf !== 'sessions-archive' && $('#sessions-archive-pop') && !$('#sessions-archive-pop').hidden) {
    $('#sessions-archive-pop').hidden = true;
    $('#btn-sessions-archive')?.setAttribute('aria-expanded', 'false');
  }
  if (sauf !== 'film') fermerMenuFilm();
  if (sauf !== 'recordings-dock' && $('#recordings-dock') && !$('#recordings-dock').hidden) {
    if (typeof ouvrirDockEnregistrements === 'function') ouvrirDockEnregistrements(false);
  }
}
function creerMenuOverflow(scope, items) {
  const wrap = document.createElement('div');
  wrap.className = 'ui-more-wrap';
  wrap.dataset.moreScope = scope;
  const btn = Object.assign(document.createElement('button'), {
    type: 'button',
    className: 'mini-btn mini-ico ui-more-btn',
    textContent: '⋯',
    title: t('ui.studio.more_actions')
  });
  btn.setAttribute('aria-expanded', 'false');
  btn.setAttribute('aria-haspopup', 'true');
  const menu = document.createElement('div');
  menu.className = 'ui-more-menu';
  menu.append(...items);
  wrap.append(btn, menu);
  return wrap;
}
document.addEventListener('click', ev => {
  const btn = ev.target && ev.target.closest ? ev.target.closest('.ui-more-btn') : null;
  if (btn) {
    ev.stopPropagation();
    const wrap = btn.closest('.ui-more-wrap');
    if (!wrap) return;
    const wasOpen = wrap.classList.contains('ouvert');
    fermerTousMenus('ui-more');
    for (const w of document.querySelectorAll('.ui-more-wrap.ouvert')) {
      if (w !== wrap) {
        w.classList.remove('ouvert');
        w.querySelector('.ui-more-btn')?.setAttribute('aria-expanded', 'false');
      }
    }
    wrap.classList.toggle('ouvert', !wasOpen);
    btn.setAttribute('aria-expanded', String(!wasOpen));
    return;
  }
  const inMenu = ev.target && ev.target.closest ? ev.target.closest('.ui-more-menu') : null;
  if (inMenu && ev.target.closest('button, a')) {
    const wrap = inMenu.closest('.ui-more-wrap');
    if (wrap && wrap.classList.contains('ouvert')) {
      wrap.classList.remove('ouvert');
      wrap.querySelector('.ui-more-btn')?.setAttribute('aria-expanded', 'false');
    }
  }
});
function positionnerPopover(pop, anchor = null) {
  if (!pop || pop.hidden) return;
  if (pop.classList.contains('sessions-menu-pop')) {
    const btn = anchor || $('#sessions-pilules .sessions-menu-btn');
    if (btn) {
      const ar = btn.getBoundingClientRect(), o = origineFixe(pop);
      pop.style.transform = '';
      pop.style.top = `${Math.round(ar.bottom + 6 - o.top)}px`;
      pop.style.left = `${Math.round(ar.left - o.left)}px`;
      const r = pop.getBoundingClientRect();
      const pad = 8;
      let left = ar.left;
      if (left + r.width > window.innerWidth - pad) left = window.innerWidth - pad - r.width;
      if (left < pad) left = pad;
      pop.style.left = `${Math.round(left - o.left)}px`;
      const availH = Math.max(140, window.innerHeight - ar.bottom - 14);
      pop.style.maxHeight = `${Math.min(340, Math.round(availH))}px`;
      return;
    }
  }
  pop.style.transform = '';
  const r = pop.getBoundingClientRect();
  const pad = 8;
  let dx = 0;
  if (r.right > window.innerWidth - pad) dx = (window.innerWidth - pad) - r.right;
  if (r.left + dx < pad) dx = pad - r.left;
  if (dx) pop.style.transform = `translateX(${Math.round(dx)}px)`;
}

function ouvrirOnglet(nom, memoriserChoix = true) {
  const wantSeance = nom === 'seance';
  const wantCredits = nom === 'credits';
  if (wantSeance) nom = 'studio';
  if (wantCredits) nom = 'reglages';
  if (!ORDRE_ONGLETS.includes(nom)) nom = 'lancer';
  fermerTousMenus(wantSeance ? 'seance-drawer' : '');
  ongletActuel = nom;
  document.body.classList.toggle('vue-studio', nom === 'studio');
  for (const b of document.querySelectorAll('[data-onglet]')) b.setAttribute('aria-selected', b.dataset.onglet === nom);
  for (const p of document.querySelectorAll('[data-panneau]')) p.hidden = p.dataset.panneau !== nom;
  if (memoriserChoix) {
    localStorage.setItem('onglet', nom);
    sauverPrefs({ activeTab: nom });
  }
  if (wantSeance) {
    ouvrirSeanceTiroir(true);
  }
  if (wantCredits && typeof selectSettingsCategory === 'function') {
    selectSettingsCategory('diagnostics', { clearSearch: true, scrollTop: false });
    const cred = $('#carte-credits');
    if (cred) {
      cred.open = true;
      requestAnimationFrame(() => scrollDansConteneur(cred, $('[data-panneau="reglages"]'), 'start', ANIME));
    }
  }
  if (nom === 'reglages' && typeof majBoutonProjetActifReglages === 'function') {
    majBoutonProjetActifReglages();
  }
  if (nom === 'integrer' && typeof rendrePanneauIntegrer === 'function' && Object.keys(TEXTES.en || {}).length > 0) {
    rendrePanneauIntegrer();
  }
  afficherPanneauNavigateur(nom === 'navigateur');
  if (typeof syncFluxMultiSSE === 'function') syncFluxMultiSSE();
  if (nom === 'studio' && vueMultiActive) {
    if (typeof appliquerGeometrieMulti === 'function') requestAnimationFrame(appliquerGeometrieMulti);
    if (!multiSseSource && typeof sonderMultiMaintenant === 'function') sonderMultiMaintenant();
  }
}
// Click-driven tab switch: panels slide + fade through View Transitions. Everything else (shortcuts, restores,
// programmatic calls) keeps the synchronous ouvrirOnglet. Falls back to it without the API, with animations off
// or on a hidden document; the transition callback runs one frame later, which is why only user clicks use it.
function ouvrirOngletAnime(nom) {
  const cible = nom === 'seance' ? 'studio' : nom === 'credits' ? 'reglages' : nom;
  const de = ORDRE_ONGLETS.indexOf(ongletActuel);
  const vers = ORDRE_ONGLETS.indexOf(cible);
  if (!ANIME || typeof document.startViewTransition !== 'function' || document.hidden || de < 0 || vers < 0 || de === vers) {
    ouvrirOnglet(nom);
    return;
  }
  const racine = document.documentElement;
  racine.style.setProperty('--vt-dir', vers > de ? 1 : -1);
  racine.classList.add('vt-onglet');
  const vt = document.startViewTransition(() => ouvrirOnglet(nom));
  // `ready` and `finished` reject when the transition is skipped (a newer click, a hidden document): the tab switch
  // still ran. Only a real failure of the switch itself (`updateCallbackDone`) is reported.
  vt.ready.catch(() => {});
  vt.updateCallbackDone.catch(e => console.error(e));
  vt.finished.catch(() => {}).finally(() => racine.classList.remove('vt-onglet'));
}
for (const b of document.querySelectorAll('[data-onglet]')) b.addEventListener('click', () => ouvrirOngletAnime(b.dataset.onglet));
for (const b of document.querySelectorAll('[data-aller]')) b.addEventListener('click', () => ouvrirOngletAnime(b.dataset.aller));

function pleinEcran(oui) { document.body.classList.toggle('plein', oui); }
addEventListener('keydown', e => {
  const tag = (e.target && e.target.tagName || '').toLowerCase();
  const dansChamp = tag === 'input' || tag === 'textarea' || tag === 'select' || (e.target && e.target.isContentEditable);
  if (e.key === 'Escape') {
    if ($('#bandeau-confirm') && !$('#bandeau-confirm').hidden) { fermerConfirm(); return; }
    if (alertesDepliees) { deplierAlertes(false); $('#btn-alertes-plus')?.focus({ preventScroll: true }); return; }
    if ($('#modal-factory-reset') && !$('#modal-factory-reset').hidden) { if (typeof fermerModalFactoryReset === 'function') fermerModalFactoryReset(); else $('#modal-factory-reset').hidden = true; return; }
    if ($('#modal-palette') && !$('#modal-palette').hidden) { window.fermerPalette?.(); return; }
    if ($('#modal-renommer') && !$('#modal-renommer').hidden) { window.fermerRenommer?.(); return; }
    if ($('#modal-supprimer-projet') && !$('#modal-supprimer-projet').hidden) { window.fermerSupprimerProjet?.(); return; }
    if ($('#modal-doctor') && !$('#modal-doctor').hidden) { $('#modal-doctor').hidden = true; return; }
    if ($('#modal-changelog') && !$('#modal-changelog').hidden) { if (typeof fermerModalChangelog === 'function') fermerModalChangelog(); else $('#modal-changelog').hidden = true; return; }
    if ($('#modal-guide') && !$('#modal-guide').hidden) { fermerGuide(true); return; }
    if ($('#modal-sans-bac') && !$('#modal-sans-bac').hidden) { $('#modal-sans-bac').hidden = true; return; }
    if ($('#modal-raccourcis') && !$('#modal-raccourcis').hidden) { $('#modal-raccourcis').hidden = true; return; }
    if ($('#studio-seance-drawer') && !$('#studio-seance-drawer').hidden) { ouvrirSeanceTiroir(false); $('#studio-seance-btn')?.focus({ preventScroll: true }); return; }
    if (document.querySelector('.perm-more-pop:not([hidden])')) { fermerMenusCartes(); return; }
    if ($('#proj-regles-pop') && !$('#proj-regles-pop').hidden) { fermerTousMenus(); $('#btn-proj-regles')?.focus(); return; }
    if ($('#instances-menu-pop') && !$('#instances-menu-pop').hidden) { fermerTousMenus(); $('#btn-instances-menu')?.focus(); return; }
    const agPop = $('#sessions-pilules .sessions-menu-pop');
    if (agPop && !agPop.hidden) { fermerTousMenus(); $('#sessions-pilules .sessions-menu-btn')?.focus(); return; }
    if ($('#studio-menu-pop') && !$('#studio-menu-pop').hidden) { fermerTousMenus(); $('#studio-menu-btn')?.focus(); return; }
    if ($('#live-plan-pop') && !$('#live-plan-pop').hidden) { fermerTousMenus(); $('#live-plan-pill')?.focus(); return; }
    if ($('#sessions-archive-pop') && !$('#sessions-archive-pop').hidden) { fermerTousMenus(); $('#btn-sessions-archive')?.focus(); return; }
    if ($('#film-pop') && !$('#film-pop').hidden) { fermerMenuFilm(); $('#filmer')?.focus(); return; }
    if ($('#recordings-dock') && !$('#recordings-dock').hidden) { ouvrirDockEnregistrements(false); $('#btn-enregistrements')?.focus(); return; }
    if (!$('#film-modal').hidden) { fermerModalFilm(); return; }
    if (!$('#ed-recherche').hidden) { fermerRechercheEditeur(); return; }
    if (document.querySelector('.multi-tile-plan-pop:not([hidden])')) { fermerPlansTuilesMulti(0); return; }
    const plusOuvert = document.querySelector('.ui-more-wrap.ouvert');
    if (plusOuvert) { fermerTousMenus(); plusOuvert.querySelector('.ui-more-btn')?.focus({ preventScroll: true }); return; }
    if (vueMultiActive && multiZoomPort) { basculerZoomTuileMulti(0); return; }
    if (document.body.classList.contains('plein') && !film) pleinEcran(false);
  }
  if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey) {
    const k = e.key.toLowerCase();
    if (k === 'k') { e.preventDefault(); window.ouvrirPalette?.('cmd'); return; }
    if (k === 'p') { e.preventDefault(); window.ouvrirPalette?.('files'); return; }
  }
  if (!dansChamp && e.key === '?') {
    e.preventDefault();
    if ($('#modal-raccourcis')) $('#modal-raccourcis').hidden = !$('#modal-raccourcis').hidden;
    return;
  }
  if (e.key === 'F11' && ongletActuel === 'studio') {
    e.preventDefault();
    pleinEcran(!document.body.classList.contains('plein'));
    return;
  }
  if (e.altKey && !e.ctrlKey && !e.shiftKey && /^[1-5]$/.test(e.key)) {
    e.preventDefault();
    ouvrirOnglet(RACCOURCIS_ONGLETS[Number(e.key) - 1]);
  }
  // Vague 3B: in Multi, editor shortcuts act on the selected tile instead of the hidden Solo editor
  const refsCible = (ongletActuel === 'studio' && vueMultiActive) ? multiTileEls.get(cleCibleMulti()) : null;
  if (refsCible && e.altKey && !e.ctrlKey && !e.shiftKey) {
    if (e.key === 'ArrowUp') { e.preventDefault(); refsCible.bPrevHunk.click(); return; }
    if (e.key === 'ArrowDown') { e.preventDefault(); refsCible.bNextHunk.click(); return; }
    if (e.key.toLowerCase() === 'd') {
      e.preventDefault();
      const stC = multiStates.get(cleCibleMulti());
      ((stC && stC.editorMode === 'code') ? refsCible.bDiff : refsCible.bCode).click();
      return;
    }
  }
  if (refsCible && (e.ctrlKey || (IS_MAC && e.metaKey)) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === 'f') {
    e.preventDefault();
    if (refsCible.edFindBar.hidden) refsCible.bFind.click();
    return;
  }
  if (ongletActuel === 'studio' && e.altKey && !e.ctrlKey && !e.shiftKey) {
    if (e.key === 'ArrowUp') { e.preventDefault(); allerHunk(-1); return; }
    if (e.key === 'ArrowDown') { e.preventDefault(); allerHunk(1); return; }
    if (e.key.toLowerCase() === 'd') {
      e.preventDefault();
      modeEditeur = modeEditeur === 'diff' ? 'code' : 'diff';
      localStorage.setItem('studio_mode', modeEditeur);
      sauverPrefs({ editorMode: modeEditeur });
      majDispositionStudio();
      if (fichierAffiche) afficherFichierEditeur(fichierAffiche, false);
      return;
    }
  }
  if (ongletActuel === 'studio' && (e.ctrlKey || (IS_MAC && e.metaKey)) && !e.altKey && !e.shiftKey) {
    if (e.key.toLowerCase() === 'b') { e.preventDefault(); $('#toggle-arbre').click(); }
    else if (e.key.toLowerCase() === 'j') { e.preventDefault(); $('#toggle-terminal').click(); }
    else if (e.key.toLowerCase() === 'f') { e.preventDefault(); ouvrirRechercheEditeur(); }
    else if (e.key.toLowerCase() === 'm' && peutMulti()) {
      e.preventDefault();
      basculerVueMulti(!vueMultiActive);
    }
  }
});

// ---- Adaptive viewport geometry (portrait, square, narrow, mini, short) ----
let lastGeoLayout = '';
function setStudioNarrowPane(pane) {
  const valid = ['editor', 'files', 'terminal', 'preview', 'activity', 'changes'];
  if (!valid.includes(pane)) pane = 'editor';
  if (lastGeoLayout === 'portrait-split' && pane === 'editor') pane = 'terminal';
  narrowStudioPane = pane;
  document.body.dataset.narrowPane = pane;
  for (const b of document.querySelectorAll('#studio-narrow-tabs [data-narrow-pane]')) {
    b.setAttribute('aria-selected', String(b.dataset.narrowPane === pane));
  }
  if (pane === 'preview' || pane === 'activity' || pane === 'changes') {
    const mapInsp = { preview: 'apercu', activity: 'activite', changes: 'changements' };
    ongletInspecteur = mapInsp[pane];
    majDispositionStudio();
  }
}
for (const b of document.querySelectorAll('#studio-narrow-tabs [data-narrow-pane]')) {
  b.addEventListener('click', () => setStudioNarrowPane(b.dataset.narrowPane));
}
if (IS_MAC) {
  const kbd = document.querySelector('#btn-palette kbd');
  if (kbd) kbd.textContent = '⌘K';
}

function majGeometrieViewport() {
  const w = window.innerWidth || document.documentElement.clientWidth || 1024;
  const h = window.innerHeight || document.documentElement.clientHeight || 768;
  const ratio = w / Math.max(1, h);
  const isPortrait = ratio < 0.92;
  const isSquare = ratio >= 0.92 && ratio <= 1.15;
  const isLandscape = ratio > 1.15;
  const isNarrow = w < 780;
  const isMini = w < 440 || h < 380;
  const isShort = h < 560;

  document.body.classList.toggle('geo-portrait', isPortrait);
  document.body.classList.toggle('geo-square', isSquare);
  document.body.classList.toggle('geo-landscape', isLandscape);
  document.body.classList.toggle('geo-narrow', isNarrow);
  document.body.classList.toggle('geo-mini', isMini);
  document.body.classList.toggle('geo-short', isShort);

  const singleWidget = URL_WIDGET && URL_WIDGET !== 'full' && URL_WIDGET !== 'studio';
  let layout = 'ide';
  if (!singleWidget && !URL_MODULES.length) {
    // Keep sections visible (stacked column layout like Multi) instead of switching to tabs
    const wantStack = w < (lastGeoLayout === 'stack' ? 900 : 860) || (isPortrait && w < 980);
    if (wantStack) layout = 'stack';
  }
  if (layout !== lastGeoLayout) {
    lastGeoLayout = layout;
    document.body.classList.remove('studio-layout-portrait-split', 'studio-layout-tabs');
    document.body.classList.toggle('studio-layout-stack', layout === 'stack');
    const bar = $('#studio-narrow-tabs');
    if (bar) bar.hidden = true;
  }
}
window.addEventListener('resize', () => {
  requestAnimationFrame(majGeometrieViewport);
}, { passive: true });
majGeometrieViewport();

// ---- Studio layout presets, toggles, splitters & preferences (persisted) ----
let voirArbre = localStorage.getItem('studio_arbre') !== '0';
let voirTerminal = localStorage.getItem('studio_terminal') !== '0';
let voirFil = localStorage.getItem('studio_fil') !== '0';
let voirCurseur = localStorage.getItem('studio_curseur') !== '0';
let presetStudio = localStorage.getItem('studio_preset') || 'ide';
if (!['ide', 'code', 'focus', ''].includes(presetStudio)) presetStudio = 'ide';
let vitesseStudio = Number(localStorage.getItem('studio_vitesse') ?? '1');
let modeEditeur = localStorage.getItem('studio_mode') === 'code' ? 'code' : 'diff';
let wrapEditeur = localStorage.getItem('studio_wrap') === '1';
let taillePoliceEd = Math.max(10, Math.min(20, Number(localStorage.getItem('studio_font') || '12.5')));
let ratioCamera = localStorage.getItem('studio_ratio') || 'auto';
if (!['auto', '16:9', '9:16'].includes(ratioCamera)) ratioCamera = 'auto';
let ongletInspecteur = localStorage.getItem('studio_insp') || 'activite';
if (!['apercu', 'activite', 'changements'].includes(ongletInspecteur)) ongletInspecteur = 'activite';
let viewportApercu = localStorage.getItem('studio_vp') || 'desktop';
let apercuBase = '', apercuPage = '';
let apercuMode = localStorage.getItem('studio_apercu_mode') || 'auto';
if (!['auto', 'capture', 'server', 'file', 'html'].includes(apercuMode)) apercuMode = 'auto';
let apercuCapture = null; // { name, dims, click, label, server, tool }
let apercuDevUrl = '';
let carteFermeeManuellement = false;
let zoneSpatialeCourante = 'project';
let dernierFilSig = '', dernierFilTs = 0, dernierFilEl = null, dernierFilCount = 1;
let nbTours = 0, dernierTourTs = 0, tourCourantEl = null, tourCourantCount = 0;
const historiqueScene = []; // chronological snapshots for timeline / replay scrubber
let timelineIdx = -1;
const multiTimeline = []; // unified chronological snapshots across all Studio Multi tiles
let tlFiltre = ''; // '' | 'ecrit' | 'erreur': which steps the arrows and auto-replay stop on
const MULTI_TIMELINE_MAX = 150;
let multiTimelineIdx = -1;
let multiLiveFollow = true;
let seulementModifies = localStorage.getItem('studio_tree_mod') === '1';
let suivreDirect = true;
let nbCmds = 0;
let nbFil = 0;
let hunksActuels = [], hunkIndex = -1;

function majDispositionStudio() {
  const sh = $('#studio-shell');
  sh.classList.toggle('sans-arbre', !voirArbre);
  sh.classList.toggle('sans-terminal', !voirTerminal);
  sh.classList.toggle('sans-fil', !voirFil);
  sh.style.setProperty('--ed-font', taillePoliceEd + 'px');
  document.body.classList.toggle('ratio-16-9', ratioCamera === '16:9');
  document.body.classList.toggle('ratio-9-16', ratioCamera === '9:16');
  $('#toggle-arbre').setAttribute('aria-pressed', String(voirArbre));
  $('#toggle-terminal').setAttribute('aria-pressed', String(voirTerminal));
  $('#toggle-fil').setAttribute('aria-pressed', String(voirFil));
  if ($('#toggle-curseur')) $('#toggle-curseur').checked = !!voirCurseur;
  if ($('#agent-curseurs')) $('#agent-curseurs').hidden = !voirCurseur;
  for (const b of document.querySelectorAll('[data-ratio]')) b.setAttribute('aria-pressed', String(b.dataset.ratio === ratioCamera));
  for (const b of document.querySelectorAll('[data-insp]')) b.setAttribute('aria-selected', String(b.dataset.insp === ongletInspecteur));
  for (const p of document.querySelectorAll('[data-insp-panneau]')) p.hidden = p.dataset.inspPanneau !== ongletInspecteur;
  for (const b of document.querySelectorAll('[data-vp]')) b.setAttribute('aria-pressed', String(b.dataset.vp === viewportApercu));
  if ($('#apercu-frame')) {
    $('#apercu-frame').classList.toggle('vp-tablet', viewportApercu === 'tablet');
    $('#apercu-frame').classList.toggle('vp-mobile', viewportApercu === 'mobile');
  }
  $('#editeur').classList.toggle('wrap', wrapEditeur);
  const mg = $('#studio-multi-grid');
  if (mg) {
    mg.style.setProperty('--ed-font', taillePoliceEd + 'px');
    mg.classList.toggle('wrap', wrapEditeur);
    if (vueMultiActive) {
      for (const st of multiStates.values()) {
        const refs = multiTileEls.get(st.cle);
        if (refs) appliquerPanneauxTuileMulti(refs, st);
      }
    }
  }
  if ($('#ed-wrap')) $('#ed-wrap').checked = !!wrapEditeur;
  $('#mode-diff').setAttribute('aria-pressed', String(modeEditeur === 'diff'));
  $('#mode-code').setAttribute('aria-pressed', String(modeEditeur === 'code'));
  if ($('#studio-vitesse')) $('#studio-vitesse').value = String(vitesseStudio);
  const aw = localStorage.getItem('studio_arbre_w'); if (aw) sh.style.setProperty('--arbre-w', aw);
  const fw = localStorage.getItem('studio_fil_w'); if (fw) sh.style.setProperty('--fil-w', fw);
  const th = localStorage.getItem('studio_term_h'); if (th) sh.style.setProperty('--term-h', th);
  if (typeof majModeIdeUI === 'function') majModeIdeUI();
}
$('#toggle-arbre').addEventListener('click', () => {
  voirArbre = !voirArbre;
  localStorage.setItem('studio_arbre', voirArbre ? '1' : '0');
  for (const st of multiStates.values()) st.panes.tree = null;
  majDispositionStudio();
  sauverPrefs({ showTree: voirArbre });
});
$('#toggle-terminal').addEventListener('click', () => {
  voirTerminal = !voirTerminal;
  localStorage.setItem('studio_terminal', voirTerminal ? '1' : '0');
  for (const st of multiStates.values()) st.panes.term = null;
  majDispositionStudio();
  sauverPrefs({ showTerminal: voirTerminal });
});
$('#toggle-fil').addEventListener('click', () => {
  voirFil = !voirFil;
  localStorage.setItem('studio_fil', voirFil ? '1' : '0');
  for (const st of multiStates.values()) st.panes.insp = null;
  majDispositionStudio();
  sauverPrefs({ showInspector: voirFil });
});
if ($('#toggle-curseur')) $('#toggle-curseur').addEventListener('change', ev => {
  voirCurseur = !!ev.currentTarget.checked;
  localStorage.setItem('studio_curseur', voirCurseur ? '1' : '0');
  majDispositionStudio();
  sauverPrefs({ showCursor: voirCurseur });
});
if ($('#studio-vitesse')) $('#studio-vitesse').addEventListener('change', ev => { vitesseStudio = Number(ev.target.value); localStorage.setItem('studio_vitesse', String(vitesseStudio)); sauverPrefs({ studioSpeed: vitesseStudio }); });
if ($('#ed-wrap')) $('#ed-wrap').addEventListener('change', ev => { wrapEditeur = !!ev.currentTarget.checked; localStorage.setItem('studio_wrap', wrapEditeur ? '1' : '0'); majDispositionStudio(); sauverPrefs({ editorWrap: wrapEditeur }); });
if ($('#ed-font-moins')) $('#ed-font-moins').addEventListener('click', () => { taillePoliceEd = Math.max(10, taillePoliceEd - 1); localStorage.setItem('studio_font', String(taillePoliceEd)); majDispositionStudio(); sauverPrefs({ editorFontSize: taillePoliceEd }); });
if ($('#ed-font-plus')) $('#ed-font-plus').addEventListener('click', () => { taillePoliceEd = Math.min(20, taillePoliceEd + 1); localStorage.setItem('studio_font', String(taillePoliceEd)); majDispositionStudio(); sauverPrefs({ editorFontSize: taillePoliceEd }); });
for (const b of document.querySelectorAll('[data-ratio]')) b.addEventListener('click', () => { ratioCamera = b.dataset.ratio; localStorage.setItem('studio_ratio', ratioCamera); majDispositionStudio(); sauverPrefs({ cameraRatio: ratioCamera }); });
for (const b of document.querySelectorAll('[data-insp]')) b.addEventListener('click', () => { ongletInspecteur = b.dataset.insp; localStorage.setItem('studio_insp', ongletInspecteur); majDispositionStudio(); sauverPrefs({ inspectorTab: ongletInspecteur }); });
for (const b of document.querySelectorAll('[data-vp]')) b.addEventListener('click', () => { viewportApercu = b.dataset.vp; localStorage.setItem('studio_vp', viewportApercu); majDispositionStudio(); sauverPrefs({ previewViewport: viewportApercu }); });
if ($('#studio-menu-btn')) {
  $('#studio-menu-btn').addEventListener('click', ev => {
    ev.stopPropagation();
    const pop = $('#studio-menu-pop');
    const ouvert = !pop.hidden;
    fermerTousMenus('studio');
    pop.hidden = ouvert;
    $('#studio-menu-btn').setAttribute('aria-expanded', String(!ouvert));
    if (!ouvert) positionnerPopover(pop);
  });
}
document.addEventListener('click', ev => {
  if (!ev.target.closest('.studio-menu-wrap')) {
    const sPop = $('#studio-menu-pop');
    if (sPop && !sPop.hidden) { sPop.hidden = true; $('#studio-menu-btn')?.setAttribute('aria-expanded', 'false'); }
  }
  if (!ev.target.closest('.inst-menu-wrap')) {
    const iPop = $('#instances-menu-pop');
    if (iPop && !iPop.hidden) { iPop.hidden = true; $('#btn-instances-menu')?.setAttribute('aria-expanded', 'false'); }
  }
  if (!ev.target.closest('#sessions-pilules')) {
    const agPop = $('#sessions-pilules .sessions-menu-pop');
    if (agPop && !agPop.hidden) { agPop.hidden = true; $('#sessions-pilules .sessions-menu-btn')?.setAttribute('aria-expanded', 'false'); }
  }
  if (!ev.target.closest('.tl-pop-anchor')) {
    const saPop = $('#sessions-archive-pop');
    if (saPop && !saPop.hidden) { saPop.hidden = true; $('#btn-sessions-archive')?.setAttribute('aria-expanded', 'false'); }
    fermerMenuFilm();
  }
});
window.addEventListener('resize', () => {
  for (const pop of [$('#instances-menu-pop'), $('#studio-menu-pop'), $('#sessions-pilules .sessions-menu-pop')]) {
    if (pop && !pop.hidden) positionnerPopover(pop);
  }
});
function estFichierPrevisualisable(chemin) {
  return /\.(md|markdown|json|svg|png|jpe?g|gif|webp|ico)$/i.test(String(chemin || ''));
}
function rendreMarkdownSimple(md) {
  const src = String(md || '').replace(/\r\n/g, '\n');
  const lines = src.split('\n');
  let html = '', inCode = false, inList = false;
  const inline = s => echappeHtml(s)
    .replace(/`([^`]+)`/g, '<code>$1</code>')
    .replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>')
    .replace(/\*([^*]+)\*/g, '<em>$1</em>');
  for (const raw of lines) {
    if (raw.trim().startsWith('```')) {
      if (inList) { html += '</ul>'; inList = false; }
      if (!inCode) { html += '<pre><code>'; inCode = true; }
      else { html += '</code></pre>'; inCode = false; }
      continue;
    }
    if (inCode) { html += echappeHtml(raw) + '\n'; continue; }
    const mH = /^(#{1,3})\s+(.*)$/.exec(raw);
    if (mH) {
      if (inList) { html += '</ul>'; inList = false; }
      const lvl = mH[1].length;
      html += `<h${lvl}>${inline(mH[2])}</h${lvl}>`;
      continue;
    }
    const mLi = /^\s*[-*+]\s+(.*)$/.exec(raw);
    if (mLi) {
      if (!inList) { html += '<ul>'; inList = true; }
      html += `<li>${inline(mLi[1])}</li>`;
      continue;
    }
    if (inList) { html += '</ul>'; inList = false; }
    if (!raw.trim()) continue;
    html += `<p>${inline(raw)}</p>`;
  }
  if (inCode) html += '</code></pre>';
  if (inList) html += '</ul>';
  return html;
}
function majBoutonsModeApercu() {
  const bar = $('#apercu-modes');
  if (!bar) return;
  const hasFile = !!(fichierAffiche && estFichierPrevisualisable(fichierAffiche.chemin));
  const hasMap = {
    auto: !!(apercuCapture || apercuDevUrl || hasFile || (apercuBase && apercuPage)),
    capture: !!apercuCapture,
    server: !!apercuDevUrl,
    file: hasFile,
    html: !!(apercuBase && apercuPage)
  };
  for (const b of bar.querySelectorAll('[data-apercu-mode]')) {
    const m = b.dataset.apercuMode;
    b.setAttribute('aria-pressed', String(m === apercuMode));
    b.classList.toggle('has-data', !!hasMap[m]);
  }
}
function resoudreModeApercuActif() {
  const hasFile = !!(fichierAffiche && estFichierPrevisualisable(fichierAffiche.chemin));
  if (apercuMode !== 'auto') return apercuMode;
  if (apercuCapture) return 'capture';
  if (apercuDevUrl) return 'server';
  if (hasFile) return 'file';
  if (apercuBase && apercuPage) return 'html';
  return 'none';
}
async function rendreApercuAdaptatif(flash = false) {
  const frame = $('#apercu-frame'), vide = $('#apercu-vide'), nom = $('#apercu-nom'), lien = $('#apercu-ouvrir'), dot = $('#insp-dot-apercu'), st = $('#apercu-statut');
  const capWrap = $('#apercu-capture-wrap'), capImg = $('#apercu-capture-img'), capPin = $('#apercu-click-pin'), capMeta = $('#apercu-capture-meta');
  const rich = $('#apercu-rich'), vpGroup = $('#apercu-vp-group');
  if (!frame || !vide) return;
  majBoutonsModeApercu();
  const mode = resoudreModeApercuActif();
  frame.hidden = true;
  if (capWrap) capWrap.hidden = true;
  if (rich) rich.hidden = true;
  vide.hidden = true;
  if (vpGroup) vpGroup.hidden = !(mode === 'server' || mode === 'html');

  if (mode === 'capture' && apercuCapture && capWrap && capImg) {
    chargerCapture(capImg, `./api/scene-capture${mcpQuery(`name=${encodeURIComponent(apercuCapture.name)}`)}`, { lien, frais: flash });
    capWrap.hidden = false;
    if (nom) nom.textContent = apercuCapture.label || apercuCapture.name;
    if (dot) { dot.hidden = false; dot.classList.remove('loading'); }
    if (st) { st.hidden = false; st.className = 'apercu-statut ok'; st.textContent = t('ui.studio.preview_capture_badge'); }
    if (capPin) {
      const dimsM = /^(\d+)x(\d+)$/.exec(apercuCapture.dims || '');
      if (apercuCapture.click && dimsM && Number(dimsM[1]) > 0 && Number(dimsM[2]) > 0) {
        const px = Math.max(0, Math.min(100, (apercuCapture.click.x / Number(dimsM[1])) * 100));
        const py = Math.max(0, Math.min(100, (apercuCapture.click.y / Number(dimsM[2])) * 100));
        capPin.style.left = `${px.toFixed(1)}%`;
        capPin.style.top = `${py.toFixed(1)}%`;
        capPin.hidden = false;
      } else {
        capPin.hidden = true;
      }
    }
    if (capMeta) {
      const parts = [];
      if (apercuCapture.dims) parts.push(apercuCapture.dims);
      if (apercuCapture.click) parts.push(t('ui.studio.preview_click_at', { x: Math.round(apercuCapture.click.x), y: Math.round(apercuCapture.click.y) }));
      if (apercuCapture.url) parts.push(apercuCapture.url);
      capMeta.textContent = parts.join(' · ');
    }
    if (flash) {
      pulseElement(capWrap, 'maj', 1400);
      pulseElement(document.querySelector('.insp-tab[data-insp="apercu"]'), 'apercu-pulse', 980);
    }
    return;
  }

  if (mode === 'server' && apercuDevUrl) {
    if (nom) nom.textContent = apercuDevUrl;
    if (lien) { lien.href = apercuDevUrl; lien.hidden = false; }
    if (dot) { dot.hidden = false; dot.classList.remove('loading'); }
    if (st) { st.hidden = false; st.className = 'apercu-statut ok'; st.textContent = t('ui.studio.preview_server_badge'); }
    frame.hidden = false;
    if (frame.dataset.liveUrl !== apercuDevUrl || flash) {
      frame.dataset.liveUrl = apercuDevUrl;
      frame.src = apercuDevUrl + (apercuDevUrl.includes('?') ? '&' : '?') + '_t=' + Date.now();
    }
    if (flash) {
      pulseElement(frame, 'maj', 1600);
      pulseElement(document.querySelector('.insp-tab[data-insp="apercu"]'), 'apercu-pulse', 980);
    }
    return;
  }

  if (mode === 'file' && fichierAffiche && estFichierPrevisualisable(fichierAffiche.chemin) && rich) {
    const ch = fichierAffiche.chemin, encore = vueGardee();
    const ext = ch.split('.').pop().toLowerCase();
    if (nom) nom.textContent = ch.split('/').pop();
    if (dot) { dot.hidden = false; dot.classList.remove('loading'); }
    if (st) { st.hidden = false; st.className = 'apercu-statut ok'; st.textContent = t('ui.studio.preview_file_badge'); }
    rich.hidden = false;
    if (/^(png|jpe?g|gif|webp|svg|ico)$/.test(ext)) {
      if (lien) lien.hidden = true;
      rich.replaceChildren(imageStudio(ch));
    } else {
      if (lien) lien.hidden = true;
      let txt = fichierAffiche.apres ?? fichierAffiche.avant ?? null;
      if (txt === null && fichierAffiche.existe) {
        const r = await api('scene-file' + mcpQuery(`path=${encodeURIComponent(ch)}&raw=1`)).catch(() => null);
        if (r && r.ok && typeof r.texte === 'string') txt = r.texte;
        if (!encore() || fichierAffiche?.chemin !== ch || resoudreModeApercuActif() !== 'file') return;
      }
      if (ext === 'json') {
        let pretty = txt || '';
        try { pretty = JSON.stringify(JSON.parse(pretty), null, 2); } catch {}
        const pre = document.createElement('pre');
        const codeEl = document.createElement('code');
        codeEl.textContent = pretty.slice(0, 40000);
        pre.append(codeEl);
        rich.replaceChildren(pre);
      } else {
        rich.innerHTML = rendreMarkdownSimple(txt || '');
      }
    }
    if (flash) {
      pulseElement(rich, 'maj', 1200);
      pulseElement(document.querySelector('.insp-tab[data-insp="apercu"]'), 'apercu-pulse', 980);
    }
    return;
  }

  if (mode === 'html' && apercuBase && apercuPage) {
    chargerApercu(apercuBase, apercuPage, flash);
    return;
  }

  if (nom) nom.textContent = t('ui.studio.preview');
  if (lien) lien.hidden = true;
  if (st) st.hidden = true;
  vide.hidden = false;
  majRadarApercu();
}
let dernierEnCoursStudio = [];
function majRadarApercu(enCoursOpt) {
  if (Array.isArray(enCoursOpt)) dernierEnCoursStudio = enCoursOpt;
  const vide = $('#apercu-vide');
  const liveEl = $('#apercu-radar-live');
  const filesEl = $('#apercu-radar-files');
  if (!vide || !liveEl) return;
  const actifs = dernierEnCoursStudio || [];
  vide.classList.toggle('en-scan', actifs.length > 0);
  if (actifs.length > 0) {
    const a = actifs[0];
    const mode = modeCurseurPourOutil(a.outil);
    const ico = ICONES[a.outil] || '🔎';
    const cible = a.cible ? String(a.cible) : '';
    const sec = typeof a.ms === 'number' && a.ms >= 1000 ? ` · ${Math.round(a.ms / 1000)}s` : '';
    liveEl.innerHTML = `<span class="apercu-radar-badge mode-${echappeHtml(mode)}"><span class="ico">${ico}</span><b>${echappeHtml(a.outil || 'scan')}</b><small>${echappeHtml(cible)}${sec}</small></span>`;
  } else {
    liveEl.innerHTML = `<span class="doux">${echappeHtml(t('ui.studio.radar_idle'))}</span>`;
  }
  if (filesEl) {
    const recents = [...fichiersTouches.values()].slice(-5).reverse();
    if (recents.length > 0) {
      filesEl.hidden = false;
      filesEl.replaceChildren();
      const lbl = Object.assign(document.createElement('div'), { className: 'apercu-radar-sub doux', textContent: t('ui.studio.radar_recent') });
      filesEl.append(lbl);
      const wrap = Object.assign(document.createElement('div'), { className: 'apercu-radar-chips' });
      for (const f of recents) {
        const btn = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'apercu-radar-chip',
          textContent: f.chemin.split('/').pop() || f.chemin,
          title: f.chemin,
        });
        btn.addEventListener('click', () => ouvrirFichierParChemin(f.chemin));
        wrap.append(btn);
      }
      filesEl.append(wrap);
    } else {
      filesEl.hidden = true;
    }
  }
}
if ($('#apercu-radar-activite')) {
  $('#apercu-radar-activite').addEventListener('click', () => {
    const tab = document.querySelector('.insp-tab[data-insp="activite"]');
    if (tab) tab.click();
  });
}
if ($('#apercu-modes')) {
  $('#apercu-modes').addEventListener('click', ev => {
    const btn = ev.target && ev.target.closest('[data-apercu-mode]');
    if (!btn) return;
    apercuMode = btn.dataset.apercuMode;
    localStorage.setItem('studio_apercu_mode', apercuMode);
    rendreApercuAdaptatif(true);
  });
}
function chargerApercu(base, page, flash = false) {
  if (!base || !page) return;
  apercuBase = base; apercuPage = page;
  majBoutonsModeApercu();
  if (apercuMode !== 'auto' && apercuMode !== 'html') return;
  if (apercuMode === 'auto' && (apercuCapture || apercuDevUrl)) return;
  const frame = $('#apercu-frame'), vide = $('#apercu-vide'), nom = $('#apercu-nom'), lien = $('#apercu-ouvrir'), dot = $('#insp-dot-apercu'), st = $('#apercu-statut');
  if (!frame) return;
  if (!frame._loadBound) {
    frame._loadBound = true;
    frame.addEventListener('load', () => {
      if ($('#insp-dot-apercu')) $('#insp-dot-apercu').classList.remove('loading');
      const s = $('#apercu-statut');
      if (s && !frame.hidden) {
        s.hidden = false;
        s.className = 'apercu-statut ok';
        s.textContent = t('ui.studio.preview_ready', { time: new Date().toLocaleTimeString().slice(0, 8) });
      }
    });
  }
  const url = base + page.split('/').map(encodeURIComponent).join('/');
  if ($('#apercu-capture-wrap')) $('#apercu-capture-wrap').hidden = true;
  if ($('#apercu-rich')) $('#apercu-rich').hidden = true;
  if ($('#apercu-vp-group')) $('#apercu-vp-group').hidden = false;
  if (nom) nom.textContent = page;
  if (lien) { lien.href = url; lien.hidden = false; }
  if (dot) { dot.hidden = false; dot.classList.add('loading'); }
  if (st) { st.hidden = false; st.className = 'apercu-statut loading'; st.textContent = t('ui.studio.preview_loading'); }
  if (vide) vide.hidden = true;
  frame.hidden = false;
  frame.dataset.liveUrl = url;
  frame.src = url + (url.includes('?') ? '&' : '?') + '_t=' + Date.now();
  if (flash) {
    pulseElement(frame, 'maj', 1800);
    pulseElement(document.querySelector('.insp-tab[data-insp="apercu"]'), 'apercu-pulse', 980);
  }
}
if ($('#apercu-recharger')) $('#apercu-recharger').addEventListener('click', () => rendreApercuAdaptatif(true));
$('#mode-diff').addEventListener('click', () => { modeEditeur = 'diff'; localStorage.setItem('studio_mode', 'diff'); majDispositionStudio(); sauverPrefs({ editorMode: 'diff' }); if (fichierAffiche) afficherFichierEditeur(fichierAffiche, false); });
$('#mode-code').addEventListener('click', () => { modeEditeur = 'code'; localStorage.setItem('studio_mode', 'code'); majDispositionStudio(); sauverPrefs({ editorMode: 'code' }); if (fichierAffiche) afficherFichierEditeur(fichierAffiche, false); });

// Shared Studio Solo/Multi helpers (A2: single source of truth for editor badge, stats, hunks, diff & code lines)
const ED_MODE_BADGE_MAP = {
  r: ['badge-lu', 'ui.studio.badge_read'],
  m: ['badge-m', 'ui.studio.badge_edit'],
  n: ['badge-n', 'ui.studio.badge_new'],
  d: ['badge-d', 'ui.studio.badge_deleted'],
};
function appliquerBadgeModeEditeur(el, etat) {
  if (!el) return;
  const cfg = ED_MODE_BADGE_MAP[etat];
  if (cfg) {
    el.className = 'ed-mode-badge ' + cfg[0];
    el.textContent = t(cfg[1]);
    el.hidden = false;
  } else {
    el.hidden = true;
  }
}
function appliquerStatsDiffEl(el, plus, moins, animer = false) {
  if (!el) return;
  if (!plus && !moins) {
    el.hidden = true;
    if (animer) el.dataset.sig = '';
    return;
  }
  el.hidden = false;
  el.innerHTML = `<span class="diff-plus">+${plus}</span><span class="diff-moins">−${moins}</span>`;
  if (animer) {
    const sig = `${plus}:${moins}`;
    if (el.dataset.sig !== sig) {
      el.dataset.sig = sig;
      pulseElement(el, 'stats-pop', 340);
    }
  }
}
function htmlLigneDiff(o, ext, type) {
  if (o && o.hm !== undefined) return o.hm;
  const baseHtml = o && o.h !== undefined ? o.h : surligner(opText(o), ext);
  if (type === '+' && o && o._addRanges) return marquerPlagesHtml(baseHtml, o._addRanges, 'diff-seg-add');
  if (type === '-' && o && o._delRanges) return marquerPlagesHtml(baseHtml, o._delRanges, 'diff-seg-del');
  return baseHtml;
}
function construireLigneDiffEl(o, ext, inclureAjoutHtml = true) {
  const type = opType(o);
  const d = document.createElement('div');
  if (type === '…' || type === 'saut') {
    d.className = 'l saut';
    d.dataset.n = '';
    d.textContent = t('ui.studio.skipped_lines', { count: o.saute ?? o.s ?? 0 });
    return d;
  }
  d.className = 'l' + (type === '+' ? ' plus' : type === '-' ? ' moins' : '');
  d.dataset.n = type === '-' ? '−' : (o.n ?? '');
  if (type !== '+' || inclureAjoutHtml) {
    d.innerHTML = htmlLigneDiff(o, ext, type);
  }
  return d;
}
function construireFragmentCodeLignes(opts) {
  const frag = document.createDocumentFragment();
  let premiereLue = null;
  const debut = Number(opts.debut) || 0;
  const fin = Number(opts.fin) || (debut ? debut + 25 : 0);
  const marquerToutLu = !!opts.marquerToutLu;
  const marquerMax = Number(opts.marquerMax) || Infinity;
  const differeLecture = !!opts.differeLecture;
  if (Array.isArray(opts.lignesHtml)) {
    const baseNum = opts.baseNum || 1;
    const startIdx = Math.max(0, Number(opts.startIdx) || 0);
    const endIdx = Math.min(opts.lignesHtml.length, Number(opts.endIdx) || opts.lignesHtml.length);
    for (let i = startIdx; i < endIdx; i++) {
      const num = baseNum + i;
      const d = document.createElement('div');
      const estLue = marquerToutLu ? (i < marquerMax) : (debut > 0 && num >= debut && num <= fin);
      d.className = 'l' + (estLue && !differeLecture ? ' ligne-lue' : '');
      if (estLue && differeLecture) d.dataset.aLire = '1';
      d.dataset.n = num;
      d.innerHTML = opts.lignesHtml[i];
      if (estLue && !premiereLue) premiereLue = d;
      frag.append(d);
    }
  } else {
    const texte = opts.texte || '';
    const lignesBrutes = texte === '' ? [] : texte.split('\n');
    const maxL = Math.min(lignesBrutes.length, Number(opts.maxLines) || lignesBrutes.length);
    for (let i = 0; i < maxL; i++) {
      const num = i + 1;
      const d = document.createElement('div');
      const estLue = marquerToutLu ? (i < marquerMax) : (debut > 0 && num >= debut && num <= fin);
      d.className = 'l' + (estLue && !differeLecture ? ' ligne-lue' : '');
      if (estLue && differeLecture) d.dataset.aLire = '1';
      d.dataset.n = num;
      d.innerHTML = surligner(lignesBrutes[i], opts.ext || '');
      if (estLue && !premiereLue) premiereLue = d;
      frag.append(d);
    }
  }
  return { frag, premiereLue };
}
function collecterHunksEditeur(codeEl) {
  if (!codeEl) return [];
  const hunks = [];
  let dansHunk = false;
  for (const el of [...codeEl.children]) {
    const mod = el.classList.contains('plus') || el.classList.contains('moins');
    if (mod && !dansHunk) { hunks.push(el); dansHunk = true; }
    else if (!mod) dansHunk = false;
  }
  return hunks;
}

function majHunks() {
  hunksActuels = collecterHunksEditeur($('#ed-code'));
  hunkIndex = hunksActuels.length ? 0 : -1;
  const desactive = hunksActuels.length === 0;
  $('#ed-prev-hunk').disabled = desactive;
  $('#ed-next-hunk').disabled = desactive;
}
function allerHunk(delta) {
  if (!hunksActuels.length) return;
  hunkIndex = (hunkIndex + delta + hunksActuels.length) % hunksActuels.length;
  const cible = hunksActuels[hunkIndex];
  if (cible && cible.isConnected) centrer($('#editeur'), cible);
}
$('#ed-prev-hunk').addEventListener('click', () => allerHunk(-1));
$('#ed-next-hunk').addEventListener('click', () => allerHunk(1));

async function copierTexte(txt) {
  try { await navigator.clipboard.writeText(txt); toast(t('ui.studio.copied')); }
  catch { toast(t('ui.studio.copy_failed'), true); }
}
$('#ed-copier').addEventListener('click', async () => {
  if (!fichierAffiche) return;
  const saisi = $('#ide-editor-wrap')?.hidden === false ? ideDrafts.get(fichierAffiche.chemin) : null;
  let contenu = saisi ? saisi.text : (fichierAffiche.apres ?? fichierAffiche.avant ?? null);
  if (contenu === null && fichierAffiche.existe) {
    const r = await api('scene-file' + mcpQuery(`path=${encodeURIComponent(fichierAffiche.chemin)}&raw=1`)).catch(() => null);
    if (r && r.ok && typeof r.texte === 'string') contenu = r.texte;
  }
  if (contenu !== null) copierTexte(contenu);
  else toast(t('ui.studio.copy_failed'), true);
});
$('#ed-copier-chemin')?.addEventListener('click', async () => {
  if (!fichierAffiche || !fichierAffiche.chemin) return;
  try {
    await navigator.clipboard.writeText(fichierAffiche.chemin);
    toast(t('ui.studio.path_copied', { path: fichierAffiche.chemin }));
  } catch { toast(t('ui.studio.copy_failed'), true); }
});
$('#ed-ouvrir-os')?.addEventListener('click', () => {
  if (!fichierAffiche || !fichierAffiche.chemin) return;
  const btn = $('#ed-ouvrir-os');
  avecChargement(btn, async () => {
    const r = await api('action', { nom: 'ouvrir-fichier', chemin: fichierAffiche.chemin, port: instancePort }).catch(e => ({ ok: false, message: e.message }));
    toast(r.message, !r.ok);
  });
});
let filtreTermErreurs = false;
function filtrerTerminal() {
  const term = $('#terminal');
  if (!term) return;
  const q = ($('#filtre-terminal')?.value || '').trim().toLowerCase();
  for (const bloc of term.querySelectorAll('.term-bloc')) {
    const estErr = bloc.dataset.ok === '0';
    const matchErr = !filtreTermErreurs || estErr;
    const matchTxt = !q || (bloc.textContent || '').toLowerCase().includes(q);
    bloc.hidden = !(matchErr && matchTxt);
  }
}
$('#filtre-terminal')?.addEventListener('input', filtrerTerminal);
$('#filtre-terminal')?.addEventListener('keydown', e => {
  if (e.key === 'Escape' && e.currentTarget.value) { e.currentTarget.value = ''; filtrerTerminal(); }
});
$('#term-erreurs')?.addEventListener('click', () => {
  filtreTermErreurs = !filtreTermErreurs;
  $('#term-erreurs').setAttribute('aria-pressed', String(filtreTermErreurs));
  filtrerTerminal();
});
$('#copier-terminal').addEventListener('click', () => {
  const txt = [...$('#terminal').querySelectorAll('.term-bloc')].filter(b => !b.hidden).map(b => b.innerText.trim()).filter(Boolean).join('\n\n');
  if (txt) copierTexte(txt);
});
$('#vider-terminal').addEventListener('click', () => {
  confirmerAction(t('ui.confirm.clear_terminal'), () => {
    $('#terminal').replaceChildren();
    nbCmds = 0;
    $('#term-compte').textContent = '';
    $('#term-dot').className = 'term-dot';
    $('#stat-cmds').textContent = '0';
  });
});

// Resizable splitters
function brancherPoignee(el, prop, storageKey, prefKey, defaut, calc) {
  el.addEventListener('dblclick', () => {
    $('#studio-shell').style.setProperty(prop, defaut);
    localStorage.removeItem(storageKey);
    sauverPrefs({ [prefKey]: null });
  });
  el.addEventListener('pointerdown', ev => {
    ev.preventDefault();
    el.setPointerCapture(ev.pointerId);
    document.body.classList.add('redim');
    el.classList.add('actif');
    let lastVal = null;
    const move = e => {
      const val = calc(e);
      if (val) {
        lastVal = val;
        $('#studio-shell').style.setProperty(prop, val);
        localStorage.setItem(storageKey, val);
      }
    };
    const up = () => {
      document.body.classList.remove('redim');
      el.classList.remove('actif');
      el.removeEventListener('pointermove', move);
      el.removeEventListener('pointerup', up);
      el.removeEventListener('pointercancel', up);
      if (lastVal) sauverPrefs({ [prefKey]: lastVal });
    };
    el.addEventListener('pointermove', move);
    el.addEventListener('pointerup', up);
    el.addEventListener('pointercancel', up);
  });
}
brancherPoignee($('#poignee-arbre'), '--arbre-w', 'studio_arbre_w', 'treeWidth', '240px', e => {
  const r = $('#studio').getBoundingClientRect();
  return Math.round(Math.max(160, Math.min(460, e.clientX - r.left))) + 'px';
});
brancherPoignee($('#poignee-fil'), '--fil-w', 'studio_fil_w', 'inspectorWidth', '255px', e => {
  const r = $('#studio').getBoundingClientRect();
  return Math.round(Math.max(190, Math.min(420, r.right - e.clientX))) + 'px';
});
brancherPoignee($('#poignee-terminal'), '--term-h', 'studio_term_h', 'terminalHeight', '185px', e => {
  const r = $('#studio-shell').getBoundingClientRect();
  return Math.round(Math.max(100, Math.min(r.height * 0.62, r.bottom - e.clientY))) + 'px';
});

// ---- Recording (Region Capture + persistent library dock + live FFmpeg progress + replay capture) ----
let film = null, compression = false, aFfmpeg = false;
let recDebut = 0, recPauseDebut = 0, recPauseTotal = 0, recOctets = 0, recChronoId = null;
let recModeActuel = 'live', filmerReplayActif = false;
let recordingsList = [];
let recordingsMeta = { totalBytes: 0, maxRecordings: 20, maxRecordingsMb: 500 };
let recordingsPollTimer = null;
let uploadingCount = 0;
let modalFilmId = null, dockPreviewId = null;
let lastFinishedRecId = null;

const formaterDuree = ms => {
  const s = Math.max(0, Math.floor((Number(ms) || 0) / 1000));
  return `${String(Math.floor(s / 60)).padStart(2, '0')}:${String(s % 60).padStart(2, '0')}`;
};
const formaterMo = bytes => ((Number(bytes) || 0) / 1048576).toFixed(1);
const filmUrlFor = (id, variant = 'mp4', download = false) =>
  `./api/film-fichier?id=${encodeURIComponent(id)}&variant=${encodeURIComponent(variant)}${download ? '&download=1' : ''}&t=${encodeURIComponent(JETON)}`;
const estRecActif = rec => rec && ['uploading', 'probing', 'encoding'].includes(rec.status);

function majHudFilm() {
  const enCours = !!film;
  const enPause = enCours && film.state === 'paused';
  const hud = $('#rec-hud');
  if (hud) hud.hidden = !enCours;
  if ($('#rec-pill')) {
    $('#rec-pill').hidden = !enCours;
    $('#rec-pill').classList.toggle('pause', enPause);
  }
  if ($('#filmer-pause')) {
    $('#filmer-pause').hidden = !enCours;
    $('#filmer-pause').textContent = enPause ? t('ui.studio.resume_record') : t('ui.studio.pause_record');
    $('#filmer-pause').dataset.tooltip = enPause ? t('ui.studio.resume_record_title') : t('ui.studio.pause_record_title');
  }
  if ($('#filmer-stop')) {
    $('#filmer-stop').hidden = !enCours;
    $('#filmer-stop').disabled = false;
    $('#filmer-stop').textContent = t('ui.studio.stop_record');
    $('#filmer-stop').dataset.tooltip = t('ui.studio.stop_record_title');
  }
  if (enCours) {
    const ecoule = (enPause ? recPauseDebut : Date.now()) - recDebut - recPauseTotal;
    $('#rec-chrono').textContent = enPause ? `${formaterDuree(ecoule)} · ${t('ui.studio.rec_paused')}` : formaterDuree(ecoule);
    $('#rec-taille').textContent = `${formaterMo(recOctets)} ${t('ui.unit.mb')}`;
  }
}
function libelleFilm() {
  majHudFilm();
  majBarreStatutEnregistrements();
}

function telechargerEnregistrement(rec, variant = 'mp4') {
  if (!rec || !rec.id) return;
  const ext = variant === 'mp4' ? 'mp4' : (rec.rawExt || 'webm');
  const safeBase = String(rec.title || rec.id).replace(/[^a-zA-Z0-9_-]+/g, '-').replace(/^-+|-+$/g, '') || rec.id;
  const a = Object.assign(document.createElement('a'), {
    href: filmUrlFor(rec.id, variant, true),
    download: `${safeBase}.${ext}`,
  });
  document.body.append(a);
  a.click();
  a.remove();
  toast(t('ui.studio.record_saved'));
}

function majBarreStatutEnregistrements() {
  const badge = $('#recordings-count');
  if (badge) {
    badge.textContent = String(recordingsList.length);
    badge.hidden = recordingsList.length === 0;
  }
  const pill = $('#rec-status-pill');
  if (!pill) return;
  if (uploadingCount > 0) {
    pill.hidden = false;
    pill.className = 'mini-btn rec-status-pill';
    pill.textContent = t('ui.studio.rec_uploading');
    pill.dataset.recId = '';
    return;
  }
  const active = recordingsList.find(estRecActif);
  if (active) {
    pill.hidden = false;
    pill.className = 'mini-btn rec-status-pill';
    pill.textContent = active.status === 'probing'
      ? t('ui.studio.rec_probing')
      : t('ui.studio.rec_encoding_pct', { pct: active.progressPct || 0, sec: (active.encodedSec || 0).toFixed(1) });
    pill.dataset.recId = active.id;
    return;
  }
  const recent = lastFinishedRecId ? recordingsList.find(r => r.id === lastFinishedRecId) : null;
  if (recent) {
    pill.hidden = false;
    pill.dataset.recId = recent.id;
    if (recent.status === 'error') {
      pill.className = 'mini-btn rec-status-pill error';
      pill.textContent = t('ui.studio.rec_error_pill');
    } else {
      const sz = recent.mp4Bytes > 0 ? recent.mp4Bytes : recent.rawBytes;
      pill.className = 'mini-btn rec-status-pill ready';
      pill.textContent = t('ui.studio.rec_ready_pill', { size: formaterMo(sz) });
    }
    return;
  }
  pill.hidden = true;
  pill.dataset.recId = '';
}

function syncModalFilmEtat() {
  const modal = $('#film-modal');
  if (!modal || modal.hidden || !modalFilmId) return;
  const rec = recordingsList.find(r => r.id === modalFilmId);
  if (!rec) { fermerModalFilm(); return; }
  const active = estRecActif(rec);
  const hasMp4 = rec.status === 'ready' && rec.mp4Bytes > 0;
  const hasRaw = rec.rawBytes > 0;
  const rawExt = (rec.rawExt || 'webm').toUpperCase();
  const dur = formaterDuree(rec.durationMs);

  const titreEl = $('#film-modal-titre');
  if (titreEl) titreEl.textContent = rec.title || t('ui.studio.modal_title');

  const metaEl = $('#film-modal-meta');
  if (metaEl) {
    if (hasMp4 && hasRaw && rec.mp4Bytes < rec.rawBytes) {
      metaEl.textContent = t('ui.studio.modal_compressed', {
        size: formaterMo(rec.mp4Bytes),
        before: formaterMo(rec.rawBytes),
        encoder: rec.encoder || 'h264',
      });
    } else if (hasMp4) {
      metaEl.textContent = t('ui.studio.modal_meta', { dur, size: formaterMo(rec.mp4Bytes), fmt: `MP4 (${rec.encoder || 'h264'})` });
    } else {
      metaEl.textContent = t('ui.studio.modal_meta', { dur, size: formaterMo(rec.rawBytes), fmt: rawExt });
    }
  }

  const fp = $('#film-progress'), fpTxt = $('#film-progress-txt'), fpFill = $('#film-progress-fill');
  if (fp) fp.hidden = !active;
  if (active) {
    if (fpTxt) {
      fpTxt.textContent = rec.status === 'probing'
        ? t('ui.studio.rec_probing')
        : t('ui.studio.rec_encoding_pct', { pct: rec.progressPct || 0, sec: (rec.encodedSec || 0).toFixed(1) });
    }
    if (fpFill) fpFill.style.width = `${Math.max(4, rec.progressPct || 0)}%`;
  }

  const btnDl = $('#film-telecharger');
  const btnRaw = $('#film-telecharger-brut');
  const btnComp = $('#film-compresser');
  if (btnDl) {
    if (active) {
      btnDl.disabled = true;
      btnDl.textContent = t('ui.studio.rec_encoding_wait', { pct: rec.progressPct || 0 });
    } else if (hasMp4) {
      btnDl.disabled = false;
      btnDl.textContent = t('ui.studio.rec_download_mp4', { size: formaterMo(rec.mp4Bytes) });
    } else if (hasRaw) {
      btnDl.disabled = false;
      btnDl.textContent = t('ui.studio.rec_download_raw_full', { ext: rec.rawExt || 'webm' });
    } else {
      btnDl.disabled = true;
      btnDl.textContent = t('ui.studio.modal_download');
    }
  }
  if (btnRaw) {
    btnRaw.hidden = !(hasRaw && (active || hasMp4));
    btnRaw.textContent = t('ui.studio.rec_download_raw_full', { ext: rec.rawExt || 'webm' });
  }
  if (btnComp) {
    btnComp.hidden = !aFfmpeg || active || hasMp4 || !hasRaw;
    btnComp.disabled = active;
    btnComp.textContent = rec.status === 'error' ? t('ui.studio.rec_retry') : t('ui.studio.modal_compress');
  }

  const v = $('#film-video');
  const wantSrc = filmUrlFor(rec.id, hasMp4 ? 'mp4' : 'raw', false);
  if (v && v.dataset.loadedVariant !== (hasMp4 ? 'mp4' : 'raw')) {
    const curTime = v.currentTime || 0;
    v.src = wantSrc;
    v.dataset.loadedVariant = hasMp4 ? 'mp4' : 'raw';
    if (curTime > 0) {
      v.addEventListener('loadedmetadata', () => { try { v.currentTime = Math.min(curTime, v.duration || curTime); } catch {} }, { once: true });
    }
  }
}

function rendreDockEnregistrements() {
  const usageEl = $('#recordings-usage');
  if (usageEl) {
    usageEl.textContent = t('ui.studio.recordings_usage', {
      count: recordingsList.length,
      max: recordingsMeta.maxRecordings || 20,
      used: formaterMo(recordingsMeta.totalBytes || 0),
      limit: recordingsMeta.maxRecordingsMb || 500,
    });
  }
  const listEl = $('#recordings-list');
  if (!listEl) return;
  if (!recordingsList.length) {
    listEl.replaceChildren(Object.assign(document.createElement('p'), {
      className: 'doux',
      textContent: t('ui.studio.recordings_empty'),
    }));
    return;
  }
  listEl.replaceChildren(...recordingsList.map(rec => {
    const active = estRecActif(rec);
    const hasMp4 = rec.status === 'ready' && rec.mp4Bytes > 0;
    const hasRaw = rec.rawBytes > 0;
    const rawExt = rec.rawExt || 'webm';

    const card = Object.assign(document.createElement('div'), {
      className: 'rec-card' + (active ? ' is-encoding' : rec.status === 'error' ? ' is-error' : ''),
    });
    card.dataset.recId = rec.id;

    const top = Object.assign(document.createElement('div'), { className: 'rec-card-top' });
    const titleEl = Object.assign(document.createElement('span'), {
      className: 'rec-card-title',
      textContent: `${rec.pinned ? '📌 ' : ''}${rec.title || rec.id}`,
      title: rec.title || rec.id,
    });
    const badges = Object.assign(document.createElement('span'), { className: 'rec-card-badges' });
    badges.append(Object.assign(document.createElement('span'), {
      className: 'rec-tag' + (rec.mode === 'replay' ? ' replay' : ''),
      textContent: rec.mode === 'replay' ? t('ui.studio.rec_mode_replay') : t('ui.studio.rec_mode_live'),
    }));
    if (hasMp4 && hasRaw && rec.mp4Bytes < rec.rawBytes) {
      const gain = Math.round((1 - rec.mp4Bytes / rec.rawBytes) * 100);
      if (gain > 0) {
        badges.append(Object.assign(document.createElement('span'), {
          className: 'rec-tag gain',
          textContent: `-${gain}%`,
        }));
      }
    }
    top.append(titleEl, badges);
    card.append(top);

    const meta = Object.assign(document.createElement('div'), { className: 'rec-card-meta' });
    const when = rec.createdAt ? new Date(rec.createdAt).toLocaleTimeString().slice(0, 5) : '';
    const parts = [formaterDuree(rec.durationMs)];
    if (hasMp4) parts.push(`MP4 ${formaterMo(rec.mp4Bytes)} ${t('ui.unit.mb')}`);
    else if (hasRaw) parts.push(`${rawExt.toUpperCase()} ${formaterMo(rec.rawBytes)} ${t('ui.unit.mb')}`);
    if (rec.encoder) parts.push(rec.encoder);
    if (rec.project) parts.push(rec.project);
    if (when) parts.push(when);
    meta.textContent = parts.join(' · ');
    card.append(meta);

    if (active) {
      const progRow = Object.assign(document.createElement('div'), { className: 'rec-card-meta' });
      progRow.textContent = rec.status === 'probing'
        ? t('ui.studio.rec_probing')
        : t('ui.studio.rec_encoding_pct', { pct: rec.progressPct || 0, sec: (rec.encodedSec || 0).toFixed(1) });
      const track = Object.assign(document.createElement('div'), { className: 'film-progress-track' });
      const fill = Object.assign(document.createElement('div'), { className: 'film-progress-fill' });
      fill.style.width = `${Math.max(4, rec.progressPct || 0)}%`;
      track.append(fill);
      card.append(progRow, track);
    } else if (rec.status === 'error' && rec.error) {
      card.append(Object.assign(document.createElement('div'), {
        className: 'rec-card-meta',
        textContent: rec.error,
      }));
    }

    const actions = Object.assign(document.createElement('div'), { className: 'rec-card-actions' });
    const btnPlay = Object.assign(document.createElement('button'), {
      type: 'button',
      className: 'mini-btn',
      textContent: t('ui.studio.rec_play'),
    });
    btnPlay.addEventListener('click', () => ouvrirApercuDockEnregistrement(rec));
    actions.append(btnPlay);

    const btnMainDl = Object.assign(document.createElement('button'), {
      type: 'button',
      className: 'mini-btn principal',
    });
    if (active) {
      btnMainDl.disabled = true;
      btnMainDl.textContent = t('ui.studio.rec_encoding_wait', { pct: rec.progressPct || 0 });
    } else if (hasMp4) {
      btnMainDl.textContent = t('ui.studio.rec_download_mp4', { size: formaterMo(rec.mp4Bytes) });
      btnMainDl.addEventListener('click', () => telechargerEnregistrement(rec, 'mp4'));
    } else {
      btnMainDl.disabled = !hasRaw;
      btnMainDl.textContent = t('ui.studio.rec_download_raw_full', { ext: rawExt });
      btnMainDl.addEventListener('click', () => telechargerEnregistrement(rec, 'raw'));
    }
    actions.append(btnMainDl);

    if (hasRaw && (active || hasMp4)) {
      const btnRaw = Object.assign(document.createElement('button'), {
        type: 'button',
        className: 'mini-btn',
        textContent: t('ui.studio.rec_download_raw', { ext: rawExt }),
      });
      btnRaw.addEventListener('click', () => telechargerEnregistrement(rec, 'raw'));
      actions.append(btnRaw);
    }

    if (aFfmpeg && !active && !hasMp4 && hasRaw) {
      const btnRetry = Object.assign(document.createElement('button'), {
        type: 'button',
        className: 'mini-btn',
        textContent: rec.status === 'error' ? t('ui.studio.rec_retry') : t('ui.studio.modal_compress'),
      });
      btnRetry.addEventListener('click', () => actionEnregistrement('retry-compress', rec.id));
      actions.append(btnRetry);
    }

    const btnPin = Object.assign(document.createElement('button'), {
      type: 'button',
      className: 'mini-btn',
      textContent: rec.pinned ? t('ui.studio.rec_unpin') : t('ui.studio.rec_pin'),
    });
    btnPin.addEventListener('click', () => actionEnregistrement(rec.pinned ? 'unpin' : 'pin', rec.id));
    actions.append(btnPin);

    const btnRename = Object.assign(document.createElement('button'), {
      type: 'button',
      className: 'mini-btn',
      textContent: t('ui.studio.rec_rename'),
    });
    btnRename.addEventListener('click', () => {
      const next = window.prompt(t('ui.studio.rec_rename_prompt'), rec.title || rec.id);
      if (next && next.trim()) actionEnregistrement('rename', rec.id, { title: next.trim() });
    });
    actions.append(btnRename);

    const btnDel = Object.assign(document.createElement('button'), {
      type: 'button',
      className: 'mini-btn danger',
      textContent: t('ui.studio.modal_discard'),
    });
    btnDel.addEventListener('click', () => demanderSuppressionEnregistrement(rec));
    actions.append(btnDel);

    card.append(actions);
    return card;
  }));
}

function ouvrirApercuDockEnregistrement(rec) {
  if (!rec) return;
  dockPreviewId = rec.id;
  const wrap = $('#recordings-preview'), v = $('#recordings-dock-video'), tit = $('#recordings-preview-title');
  if (tit) tit.textContent = rec.title || rec.id;
  if (wrap) wrap.hidden = false;
  if (v) {
    v.src = filmUrlFor(rec.id, rec.status === 'ready' && rec.mp4Bytes > 0 ? 'mp4' : 'raw', false);
    v.play().catch(() => {});
  }
}

function fermerApercuDockEnregistrement() {
  dockPreviewId = null;
  const wrap = $('#recordings-preview'), v = $('#recordings-dock-video');
  if (v) { v.pause(); v.removeAttribute('src'); v.load(); }
  if (wrap) wrap.hidden = true;
}

function ouvrirDockEnregistrements(open, previewId = null) {
  const dock = $('#recordings-dock');
  const btn = $('#btn-enregistrements');
  if (!dock) return;
  const show = !!open;
  if (show) fermerTousMenus('recordings-dock');
  dock.hidden = !show;
  if (btn) btn.setAttribute('aria-expanded', String(show));
  if (show) {
    chargerEnregistrements(true).then(() => {
      if (previewId) {
        const found = recordingsList.find(r => r.id === previewId);
        if (found) ouvrirApercuDockEnregistrement(found);
      }
    });
  } else {
    // Closing the dock NEVER deletes any recording.
    fermerApercuDockEnregistrement();
  }
}

async function chargerEnregistrements(dire = false) {
  const reprogrammer = () => {
    if (!recordingsList.some(estRecActif) || recordingsPollTimer) return;
    recordingsPollTimer = setTimeout(() => {
      recordingsPollTimer = null;
      chargerEnregistrements();
    }, 900);
  };
  try {
    const r = await api('films');
    if (r && r.ok && Array.isArray(r.recordings)) {
      const prevActive = new Set(recordingsList.filter(estRecActif).map(x => x.id));
      recordingsList = r.recordings;
      recordingsMeta = {
        totalBytes: r.totalBytes || 0,
        maxRecordings: r.maxRecordings || 20,
        maxRecordingsMb: r.maxRecordingsMb || 500,
      };
      if (typeof r.hasFfmpeg === 'boolean') aFfmpeg = r.hasFfmpeg;
      for (const rec of recordingsList) {
        if (prevActive.has(rec.id) && !estRecActif(rec)) {
          lastFinishedRecId = rec.id;
          if (rec.status === 'ready' && rec.mp4Bytes > 0 && rec.rawBytes > 0 && rec.mp4Bytes < rec.rawBytes) {
            toast(t('ui.studio.record_compressed', {
              size: formaterMo(rec.mp4Bytes),
              before: formaterMo(rec.rawBytes),
              encoder: rec.encoder || 'h264',
            }));
          } else if (rec.status === 'error') {
            toast(t('ui.studio.compress_failed', { err: rec.error || t('ui.err.request_failed') }), true);
          }
        }
      }
      compression = uploadingCount > 0 || recordingsList.some(estRecActif);
      majGlobalProgress();
      majBarreStatutEnregistrements();
      rendreDockEnregistrements();
      syncModalFilmEtat();
    }
  } catch (e) {
    if (dire) toast(e.message, true);
  }
  reprogrammer();   // a missed poll must not freeze the progress of a running encode
}

async function actionEnregistrement(action, id = '', extra = {}) {
  try {
    const r = await api('film-action', { action, id, ...extra });
    if (!r || !r.ok) {
      toast((r && r.erreur) || t('ui.err.request_failed'), true);
      return;
    }
    if (action === 'delete') {
      if (modalFilmId === id) fermerModalFilm();
      if (dockPreviewId === id) fermerApercuDockEnregistrement();
      if (lastFinishedRecId === id) lastFinishedRecId = null;
      toast(t('ui.studio.rec_deleted'));
    }
    await chargerEnregistrements();
  } catch (e) {
    toast(e.message, true);
  }
}

function demanderSuppressionEnregistrement(rec) {
  if (!rec) return;
  confirmerAction(t('ui.studio.rec_delete_confirm', { title: rec.title || rec.id }), () => actionEnregistrement('delete', rec.id));
}

function fermerModalFilm() {
  // Closing the preview modal NEVER deletes the recording; it stays in the library.
  const v = $('#film-video');
  if (v) { v.pause(); v.removeAttribute('src'); delete v.dataset.loadedVariant; v.load(); }
  modalFilmId = null;
  if ($('#film-modal')) $('#film-modal').hidden = true;
}

function ouvrirModalFilmParId(id) {
  const rec = recordingsList.find(r => r.id === id);
  if (!rec) return;
  fermerApercuDockEnregistrement();
  modalFilmId = rec.id;
  if ($('#film-modal')) $('#film-modal').hidden = false;
  const v = $('#film-video');
  if (v) delete v.dataset.loadedVariant;
  syncModalFilmEtat();
}

async function envoyerPriseServeur(blob, ext, dureeMs, mode = 'live') {
  uploadingCount += 1;
  compression = true;
  majGlobalProgress();
  majBarreStatutEnregistrements();
  try {
    const projName = (dernierMcp && dernierMcp.dossier) ? nomDossier(dernierMcp.dossier) : '';
    const headers = {
      'X-Token': JETON,
      'X-Film-Project': encodeURIComponent(projName),
      'X-Film-Mode': mode === 'replay' ? 'replay' : 'live',
      'X-Film-Duration-Ms': String(Math.max(0, Math.round(dureeMs || 0))),
      'X-Film-Ext': ext || 'webm',
      'X-Film-Compress': aFfmpeg ? '1' : '0',
    };
    const envoi = await fetch('./api/film', { method: 'POST', headers, body: blob });
    if (!envoi.ok) throw new Error((await envoi.json().catch(() => ({}))).erreur || envoi.statusText || `HTTP ${envoi.status}`);
    const data = await envoi.json();
    if (data && data.id) lastFinishedRecId = data.id;
    toast(mode === 'replay'
      ? t('ui.studio.rec_replay_done')
      : (aFfmpeg ? t('ui.studio.rec_encoding_bg') : t('ui.studio.rec_saved_dock')));
  } catch (e) {
    // The take exists only here: hand it to the user as a file instead of losing it.
    const nom = `rebound-${new Date().toISOString().slice(0, 19).replace(/[:T]/g, '-')}.${ext || 'webm'}`;
    const lien = Object.assign(document.createElement('a'), { href: URL.createObjectURL(blob), download: nom });
    lien.click();
    setTimeout(() => URL.revokeObjectURL(lien.href), 60000);
    toast(t('ui.studio.rec_error_saved', { err: e.message, name: nom }), true);
  } finally {
    uploadingCount = Math.max(0, uploadingCount - 1);
    await chargerEnregistrements();
  }
}

$('#film-modal-fermer')?.addEventListener('click', fermerModalFilm);
$('#film-supprimer')?.addEventListener('click', () => {
  const rec = recordingsList.find(r => r.id === modalFilmId);
  if (rec) demanderSuppressionEnregistrement(rec);
});
// Clicking outside the modal closes preview only — NEVER discards the recording.
$('#film-modal')?.addEventListener('click', ev => { if (ev.target === $('#film-modal')) fermerModalFilm(); });
$('#film-telecharger')?.addEventListener('click', () => {
  const rec = recordingsList.find(r => r.id === modalFilmId);
  if (!rec || estRecActif(rec)) return;
  const variant = (rec.status === 'ready' && rec.mp4Bytes > 0) ? 'mp4' : 'raw';
  telechargerEnregistrement(rec, variant);
});
$('#film-telecharger-brut')?.addEventListener('click', () => {
  const rec = recordingsList.find(r => r.id === modalFilmId);
  if (rec) telechargerEnregistrement(rec, 'raw');
});
$('#film-compresser')?.addEventListener('click', () => {
  if (modalFilmId) actionEnregistrement('retry-compress', modalFilmId);
});
$('#btn-enregistrements')?.addEventListener('click', ev => {
  ev.stopPropagation();
  const dock = $('#recordings-dock');
  ouvrirDockEnregistrements(dock ? dock.hidden : true);
});
$('#rec-status-pill')?.addEventListener('click', ev => {
  ev.stopPropagation();
  const rid = ev.currentTarget.dataset.recId || null;
  ouvrirDockEnregistrements(true, rid);
});
$('#recordings-dock-fermer')?.addEventListener('click', () => ouvrirDockEnregistrements(false));
$('#recordings-prune')?.addEventListener('click', () => confirmerAction(t('ui.confirm.prune_recordings'), () => actionEnregistrement('prune')));
$('#recordings-preview-close')?.addEventListener('click', fermerApercuDockEnregistrement);
$('#recordings-preview-expand')?.addEventListener('click', () => {
  if (dockPreviewId) ouvrirModalFilmParId(dockPreviewId);
});

function creerEnregistreur(flux, format) {
  const essais = [
    { mimeType: format.type, videoBitsPerSecond: format.debit, ext: format.ext },
    { mimeType: 'video/mp4;codecs=avc1.640033', videoBitsPerSecond: format.debit, ext: 'mp4' },
    { mimeType: 'video/webm;codecs=h264', videoBitsPerSecond: format.debit, ext: 'webm' },
    { mimeType: 'video/webm;codecs=vp8', videoBitsPerSecond: Math.min(format.debit, 4e6), ext: 'webm' },
    { mimeType: 'video/webm;codecs=vp9', videoBitsPerSecond: Math.min(format.debit, 4e6), ext: 'webm' },
    { mimeType: 'video/webm', videoBitsPerSecond: Math.min(format.debit, 4e6), ext: 'webm' },
    { mimeType: '', videoBitsPerSecond: undefined, ext: 'webm' },
  ];
  for (const c of essais) {
    if (c.mimeType && !MediaRecorder.isTypeSupported(c.mimeType)) continue;
    try {
      const opts = c.mimeType ? { mimeType: c.mimeType, videoBitsPerSecond: c.videoBitsPerSecond } : undefined;
      const rec = new MediaRecorder(flux, opts);
      return { rec, type: rec.mimeType || c.mimeType || 'video/webm', ext: (rec.mimeType || c.mimeType).startsWith('video/mp4') ? 'mp4' : c.ext };
    } catch {}
  }
  throw new Error(t('ui.studio.rec_unavailable'));
}

addEventListener('beforeunload', e => { if (film || uploadingCount > 0 || aBrouillonNonEnregistre()) e.preventDefault(); });
// Region Capture API: only the workspace is in the picture, never the bar with the recording buttons.
let filmPiste = null;
async function recadrerFilm() {
  const zone = vueMultiActive ? $('#studio-multi-grid') : $('#studio-shell');
  if (!filmPiste || !zone || typeof window.CropTarget === 'undefined' || typeof filmPiste.cropTo !== 'function') return;
  // Refused when a window or a screen was shared instead of this tab: the video then shows what was shared.
  try { await filmPiste.cropTo(await window.CropTarget.fromElement(zone)); } catch {}
}
async function filmer(opts = {}) {
  if (film) {
    try { if (film.state !== 'inactive') film.stop(); } catch {}
    return;
  }
  const mode = opts.mode === 'replay' ? 'replay' : 'live';
  if (mode === 'replay' && (vueMultiActive ? multiTimeline : historiqueScene).length < 2) {
    return toast(t('ui.studio.rec_replay_need_steps'), true);
  }
  if (!navigator.mediaDevices || typeof navigator.mediaDevices.getDisplayMedia !== 'function') {
    return toast(t('ui.studio.rec_error', { err: t('ui.studio.rec_unavailable') }), true);
  }
  fermerTousMenus();   // nothing open may end up in the video
  let flux;
  try {
    flux = await navigator.mediaDevices.getDisplayMedia({
      video: { frameRate: { ideal: 30, max: 60 }, displaySurface: 'browser' },
      audio: false,
      preferCurrentTab: true,
      selfBrowserSurface: 'include',
      surfaceSwitching: 'include',
    });
  } catch (e) { return toast(t('ui.studio.record_cancelled', { err: e.message }), true); }

  const piste = flux.getVideoTracks()[0];
  if (piste && 'contentHint' in piste) { try { piste.contentHint = 'motion'; } catch {} }
  filmPiste = piste;
  await recadrerFilm();

  const { width = 1920, height = 1080 } = (piste && typeof piste.getSettings === 'function') ? piste.getSettings() : {};
  const pref = choisirFilm(m => MediaRecorder.isTypeSupported(m), aFfmpeg, width, height);
  let recObj;
  try { recObj = creerEnregistreur(flux, pref); }
  catch (e) { flux.getTracks().forEach(tr => tr.stop()); return toast(t('ui.studio.rec_error', { err: e.message }), true); }

  const morceaux = [];
  recDebut = Date.now(); recPauseDebut = 0; recPauseTotal = 0; recOctets = 0;
  recModeActuel = mode;
  filmerReplayActif = mode === 'replay';
  film = recObj.rec;
  film.ondataavailable = e => { if (e.data && e.data.size) { morceaux.push(e.data); recOctets += e.data.size; } };
  film.onerror = e => { toast(t('ui.studio.rec_error', { err: (e.error && e.error.message) || t('ui.err.request_failed') }), true); };
  film.onstop = () => {
    clearInterval(recChronoId); recChronoId = null;
    const dureeMs = (recPauseDebut ? recPauseDebut : Date.now()) - recDebut - recPauseTotal;
    const stopMode = recModeActuel;
    const wasReplayRec = filmerReplayActif;
    filmerReplayActif = false;
    recModeActuel = 'live';
    flux.getTracks().forEach(tr => tr.stop());
    film = null;
    filmPiste = null;
    document.body.classList.remove('filme');
    if (wasReplayRec && typeof arreterReplay === 'function') arreterReplay(true);
    libelleFilm();
    if (typeof majBarreTimeline === 'function') majBarreTimeline();
    const blob = new Blob(morceaux, { type: recObj.type });
    if (!blob.size) return toast(t('ui.studio.rec_empty'), true);
    // Upload in background to persistent library — NEVER force fullscreen modal.
    envoyerPriseServeur(blob, recObj.ext, dureeMs, stopMode);
  };
  if (piste) piste.addEventListener('ended', () => { if (film && film.state !== 'inactive') film.stop(); });
  try {
    film.start(1000);
  } catch (e) {
    flux.getTracks().forEach(tr => tr.stop());
    film = null;
    filmerReplayActif = false;
    return toast(t('ui.studio.rec_error', { err: e.message }), true);
  }
  document.body.classList.add('filme');
  libelleFilm();
  if (typeof majBarreTimeline === 'function') majBarreTimeline();
  recChronoId = setInterval(majHudFilm, 500);

  if (mode === 'replay') {
    const startIdx = Number.isInteger(opts.startIdx) ? opts.startIdx : 0;
    const speed = Number(opts.speed) > 0 ? Number(opts.speed) : tlReplayVitesse;
    tlReplayVitesse = speed;
    if ($('#tl-speed')) $('#tl-speed').value = String(speed);
    const recRef = film;
    await pause(300);
    if (!film || film !== recRef || film.state === 'inactive') return;
    allerTimeline(startIdx);
    demarrerReplay({
      startIdx,
      onFinish: async () => {
        await pause(600);
        while (film === recRef && film.state === 'paused') await pause(120);
        if (film && film === recRef && film.state !== 'inactive') {
          try { film.stop(); } catch {}
        }
      },
    });
  }
}
$('#filmer-stop')?.addEventListener('click', () => filmer());
$('#filmer-pause')?.addEventListener('click', () => {
  if (!film) return;
  if (film.state === 'recording') { recPauseDebut = Date.now(); film.pause(); }
  else if (film.state === 'paused') { recPauseTotal += Date.now() - recPauseDebut; recPauseDebut = 0; film.resume(); }
  majHudFilm();
});

// ---- Studio: live file tree, live typed code, scrolling terminal (data: /api/scene?pre=1; fallback: scene-logique.js) ----
const { diffLignes, fenetre, surligner, choisirEntree, reperes, choisirFilm, opType, opText, enrichirOpsDiffIntra, marquerPlagesHtml, peutAnimer, dureeCurseur, SEUILS_RATTRAPAGE, entreeLecture, majEntreeLecture, allegerFrise, pasSuivant, annulablesDepuis, agentsDuProjet, agentDeLAction, agentsDeLOnglet, titreDiscussion } = window.SceneLogique;
const FRAPPE_MS = 380, CONTEXTE = 40, TERMINAL_MAX = 80, FICHIERS_MAX = 25, ONGLETS_MAX = 20, FIL_MAX = 100, TIMELINE_MAX = 60, RATTRAPAGE = SEUILS_RATTRAPAGE.solo, RATTRAPAGE_MULTI = SEUILS_RATTRAPAGE.multi, MEM_BUDGET_TEXTE = 4 * 1024 * 1024;
const pause = ms => new Promise(r => setTimeout(r, ms));
// ---- Moteur d'animation Studio : une seule politique pour Solo et Multi ----
// vitesseStudio: 0 = instant, 1 = normal, 2 = fast. `vite` = queue is catching up (thresholds: SEUILS_RATTRAPAGE).
const animerActif = () => ANIME && vitesseStudio !== 0;
const animerPeut = vite => peutAnimer(ANIME, vitesseStudio, vite);
const vit = (normal, rapide) => (vitesseStudio === 2 ? rapide : normal);
let sceneDepuis = 0, sceneVue = false, attente = [], enJeu = false, racine = null, rafraichirArbre = false;
const centrer = (boite, el, smooth = false) => {
  if (!boite || !el) return;
  const relTop = el.offsetTop - boite.scrollTop;
  if (relTop >= boite.clientHeight * 0.18 && relTop <= boite.clientHeight * 0.78) return;
  const target = Math.max(0, el.offsetTop - boite.clientHeight / 2);
  if (smooth && animerActif() && attente.length < 3) {
    boite.scrollTo({ top: target, behavior: 'smooth' });
  } else {
    boite.scrollTop = target;
  }
};

const EXT_COULEURS = { js: '#f7df1e', mjs: '#f7df1e', ts: '#3178c6', html: '#e34f26', htm: '#e34f26', css: '#38bdf8', json: '#a3e635', ps1: '#60a5fa', lua: '#818cf8', luau: '#818cf8', md: '#cbd5e1', py: '#facc15', sh: '#34d399' };
const fichiersTouches = new Map(); // chemin -> { chemin, outil, avant, apres, ops, lignesHtml, existe, erreur, plus, moins, etat }
const ordreOngletsEd = [];         // most-recently-edited first
let fichierAffiche = null;

function estimerTailleEntree(info) {
  if (!info) return 0;
  let n = 0;
  if (typeof info.avant === 'string') n += info.avant.length;
  if (typeof info.apres === 'string') n += info.apres.length;
  if (Array.isArray(info.lignesHtml)) n += info.lignesHtml.length * 80;
  if (Array.isArray(info.ops)) n += info.ops.length * 90;
  return n;
}
// The file on screen and files with unsaved typing are never dropped to save memory.
const fichierRetenu = chemin => (fichierAffiche && chemin === fichierAffiche.chemin) || !!ideDrafts.get(chemin)?.dirty;
function ajouterOnglet(chemin, devant = true) {
  const idx = ordreOngletsEd.indexOf(chemin);
  if (idx !== -1 && !devant) return;
  if (idx !== -1) ordreOngletsEd.splice(idx, 1);
  ordreOngletsEd.unshift(chemin);
  if (ordreOngletsEd.length <= ONGLETS_MAX) return;
  const trop = ordreOngletsEd.findLastIndex((ch, i) => i > 0 && !fichierRetenu(ch));
  if (trop !== -1) ordreOngletsEd.splice(trop, 1);
}
function elaguerMemoireFichiers() {
  while (fichiersTouches.size > FICHIERS_MAX) {
    const vieux = [...fichiersTouches.keys()].find(ch => !fichierRetenu(ch));
    if (vieux === undefined) break;
    fichiersTouches.delete(vieux);
    const idx = ordreOngletsEd.indexOf(vieux);
    if (idx !== -1) ordreOngletsEd.splice(idx, 1);
  }
  let total = 0;
  for (const v of fichiersTouches.values()) total += estimerTailleEntree(v);
  if (total <= MEM_BUDGET_TEXTE) return;
  const keys = [...fichiersTouches.keys()];
  const keepTail = Math.max(0, keys.length - 4);
  for (let i = 0; i < keepTail && total > MEM_BUDGET_TEXTE; i++) {
    const k = keys[i];
    if (fichierAffiche && k === fichierAffiche.chemin) continue;
    const v = fichiersTouches.get(k);
    const sz = estimerTailleEntree(v);
    if (sz > 0) {
      v.avant = null;
      v.apres = null;
      v.lignesHtml = null;
      v.ops = null;
      total -= sz;
    }
  }
}
// Any project file can be opened on demand from the file tree, Ctrl+P Quick Open or a kept draft.
const entreeOuverte = chemin => ({
  chemin,
  outil: 'open',
  avant: null,
  apres: null,
  ops: null,
  lignesHtml: null,
  existe: true,
  erreur: '',
  changeId: 0,
  sessionId: '',
  plus: 0,
  moins: 0,
  etat: 'r',
});
function ouvrirFichierParChemin(chemin) {
  let info = fichiersTouches.get(chemin);
  if (!info) {
    info = entreeOuverte(chemin);
    fichiersTouches.set(chemin, info);
    elaguerMemoireFichiers();
  }
  ajouterOnglet(chemin, false);
  suivreDirect = ordreOngletsEd[0] === chemin;
  majBoutonSuivre();
  afficherFichierEditeur(info, false);
  if (lastGeoLayout === 'tabs') setStudioNarrowPane('editor');
  emettreEmbedEvent('rebound:file-select', { path: chemin, port: instancePort });
}

function demanderFermetureOnglet(chemin) {
  if (!ideDrafts.get(chemin)?.dirty) { fermerOngletEditeur(chemin); return; }
  confirmerAction(t('ui.confirm.ide_close', { path: chemin }), () => fermerOngletEditeur(chemin), { always: true });
}
function fermerOngletEditeur(chemin) {
  ideDrafts.delete(chemin);
  const idx = ordreOngletsEd.indexOf(chemin);
  if (idx !== -1) ordreOngletsEd.splice(idx, 1);
  if (fichierAffiche && fichierAffiche.chemin === chemin) {
    const nextPath = ordreOngletsEd[Math.min(idx, ordreOngletsEd.length - 1)] || '';
    const nextInfo = nextPath ? fichiersTouches.get(nextPath) : null;
    if (nextInfo) {
      afficherFichierEditeur(nextInfo, false);
    } else {
      fichierAffiche = null;
      $('#ed-code').replaceChildren();
      $('#ed-vide').hidden = false;
      $('#ed-titre').textContent = t('ui.studio.editor_idle');
      $('#ed-titre').className = '';
      $('#ed-stats').hidden = true;
      $('#ed-badge').hidden = true;
      $('#ed-annuler').hidden = true;
      $('#ed-copier').disabled = true;
      if ($('#ed-copier-chemin')) $('#ed-copier-chemin').disabled = true;
      if ($('#ed-ouvrir-os')) $('#ed-ouvrir-os').disabled = true;
      $('#reperes').replaceChildren();
      if ($('#ide-editor-wrap')) $('#ide-editor-wrap').hidden = true;
      if ($('#ide-conflict-bar')) $('#ide-conflict-bar').hidden = true;
      if ($('#editeur')) $('#editeur').hidden = false;
      majOngletsEditeur();
      if (typeof majModeIdeUI === 'function') majModeIdeUI();
    }
  } else {
    majOngletsEditeur();
  }
}

function majBoutonSuivre() {
  const b = $('#ed-suivre');
  b.setAttribute('aria-pressed', String(suivreDirect));
  b.textContent = suivreDirect ? t('ui.studio.follow_live') : t('ui.studio.paused_live');
}
$('#ed-suivre').addEventListener('click', () => {
  suivreDirect = !suivreDirect;
  majBoutonSuivre();
  if (suivreDirect && ordreOngletsEd.length) {
    const dernier = fichiersTouches.get(ordreOngletsEd[0]);
    if (dernier && dernier !== fichierAffiche) afficherFichierEditeur(dernier, false);
  }
});

function insererTrie(parent, nom, noeud, appendDirect = false) {
  parent.enfants.set(nom, noeud);
  if (appendDirect) {
    parent.el.append(noeud.el);
    return;
  }
  let avantEl = null;
  for (const [k, v] of parent.enfants) {
    if (k !== nom && k.localeCompare(nom) > 0) {
      if (!avantEl || k.localeCompare(avantEl.k) < 0) avantEl = { k, el: v.el };
    }
  }
  parent.el.insertBefore(noeud.el, avantEl ? avantEl.el : null);
}
function appliquerEtatArbreNoeud(chemin, noeud) {
  const info = fichiersTouches.get(chemin);
  const el = noeud.el;
  el.classList.remove('touche-m', 'touche-n', 'touche-d', 'touche-r', 'cliquable', 'courant', 'agent-live');
  el.style.removeProperty('--agent-c');
  const oldTag = el.querySelector('.f-agent');
  if (oldTag) oldTag.remove();
  const badge = el.querySelector('.f-badge');
  if (info) {
    el.classList.add('cliquable', 'touche-' + info.etat);
    if (badge) badge.textContent = info.etat === 'n' ? '+' : info.etat === 'd' ? 'D' : info.etat === 'r' ? '👁' : 'M';
  } else if (badge) {
    badge.textContent = '';
  }
  const liveSid = fichiersActifsParAgent.get(chemin);
  if (liveSid) {
    const s = infoSession(liveSid);
    if (s) {
      el.classList.add('agent-live');
      el.style.setProperty('--agent-c', s.couleur);
      const tag = Object.assign(document.createElement('span'), { className: 'f-agent', textContent: s.label });
      tag.style.setProperty('--agent-c', s.couleur);
      el.insertBefore(tag, badge || null);
    }
  }
  if (fichierAffiche && fichierAffiche.chemin === chemin) el.classList.add('courant');
}
function zonePourChemin(chemin) {
  const s = String(chemin || '').trim();
  if (s.startsWith('@')) return 'shared';
  if (/^(?:[A-Za-z]:[\\/]|\/)/.test(s)) return 'host';
  return 'project';
}
function normaliserZoneCarte(zone) {
  if (zone === 'shared' || zone === 'host') return 'host';
  if (zone === 'web') return 'web';
  if (zone === 'ext') return 'ext';
  return 'project';
}
function majCarteDots() {
  const mapEl = $('#studio-map');
  if (!mapEl) return;
  const parZone = { project: [], host: [], web: [], ext: [] };
  for (const s of sessionMetaMap.values()) {
    const z = normaliserZoneCarte(s.lastZone || 'project');
    parZone[z].push(s);
  }
  for (const z of Object.keys(parZone)) {
    const box = mapEl.querySelector(`[data-map-dots="${z}"]`);
    if (!box) continue;
    box.replaceChildren(...parZone[z].map(s => {
      const i = Object.assign(document.createElement('i'), { title: s.label });
      i.style.setProperty('--sess-c', s.couleur);
      return i;
    }));
  }
}
function majCarteSpatiale(zone, cible = '', sessionId = '') {
  const mapEl = $('#studio-map');
  if (!mapEl) return;
  const z = normaliserZoneCarte(zone);
  const estHorsProjet = z !== 'project';
  if (estHorsProjet && !carteFermeeManuellement) {
    mapEl.hidden = false;
    syncToggleMinimap();
  }
  const prevZone = zoneSpatialeCourante;
  zoneSpatialeCourante = z;
  mapEl.dataset.zone = z;
  mapEl.classList.toggle('zone-outside', z === 'host');
  mapEl.classList.toggle('zone-web', z === 'web');
  mapEl.classList.toggle('zone-ext', z === 'ext');
  for (const n of mapEl.querySelectorAll('.map-node')) {
    const actif = n.dataset.mapZone === z;
    n.classList.toggle('actif', actif);
    if (actif && prevZone !== z && ANIME) pulseElement(n, 'map-pulse', 560);
  }
  if (prevZone !== z && ANIME) {
    const link = mapEl.querySelector(`[data-map-link="${z}"]`) || mapEl.querySelector(`[data-map-link="${prevZone}"]`);
    if (link) pulseElement(link, 'transit', 600);
  }
  const cross = $('#studio-map-crossing');
  if (cross) cross.hidden = !estHorsProjet;
  const tgt = $('#studio-map-target');
  if (tgt) {
    tgt.textContent = cible || '';
    tgt.title = cible || '';
  }
  if (sessionId) {
    const s = infoSession(sessionId);
    if (s) s.lastZone = zone || 'project';
  }
  majCarteDots();
}
function syncToggleMinimap() {
  const cb = $('#toggle-minimap');
  const mapEl = $('#studio-map');
  if (cb && mapEl) cb.checked = !mapEl.hidden;
}
function definirVisibiliteMinimap(visible) {
  const mapEl = $('#studio-map');
  carteFermeeManuellement = !visible;
  if (mapEl) mapEl.hidden = !visible;
  syncToggleMinimap();
}
if ($('#studio-map-close')) {
  $('#studio-map-close').addEventListener('click', () => definirVisibiliteMinimap(false));
}
if ($('#toggle-minimap')) {
  $('#toggle-minimap').addEventListener('change', ev => definirVisibiliteMinimap(!!ev.currentTarget.checked));
}
function segmentsPourChemin(chemin) {
  const clean = String(chemin || '').replace(/\\/g, '/').replace(/\/+$/, '');
  const zone = zonePourChemin(clean);
  if (zone === 'project') {
    return { zone, parts: clean.split('/').filter(Boolean) };
  }
  if (zone === 'shared') {
    const parts = clean.split('/').filter(Boolean);
    return { zone, parts: ['__zone_shared__', ...parts] };
  }
  const rawParts = clean.split('/').filter(Boolean);
  return { zone, parts: ['__zone_host__', ...rawParts] };
}
function obtenirConteneurZoneArbre(zoneKey) {
  if (!racine) return null;
  if (racine.enfants.has(zoneKey)) return racine.enfants.get(zoneKey);
  const isShared = zoneKey === '__zone_shared__';
  const d = document.createElement('details');
  d.className = 'tree-zone ' + (isShared ? 'tree-zone-shared' : 'tree-zone-host');
  d.open = true;
  const lbl = isShared ? t('ui.studio.tree_zone_shared') : t('ui.studio.tree_zone_host');
  d.append(Object.assign(document.createElement('summary'), { textContent: (isShared ? '🔗 ' : '💻 ') + lbl }));
  const node = { el: d, enfants: new Map(), isZone: true };
  racine.enfants.set(zoneKey, node);
  racine.el.append(d);
  pulseElement(d, 'zone-flash', 900);
  return node;
}
function ajouterFichier(chemin, neuf, appendDirect = false, estDossier = false) {
  if (!racine || !chemin || chemin === '.' || chemin === './') return null;
  const { zone, parts } = segmentsPourChemin(chemin);
  if (!parts.length) return null;
  let n = racine;
  let startIdx = 0;
  if (parts[0] === '__zone_shared__' || parts[0] === '__zone_host__') {
    n = obtenirConteneurZoneArbre(parts[0]);
    startIdx = 1;
  }
  const dirParts = estDossier ? parts.slice(startIdx) : parts.slice(startIdx, -1);
  for (const p of dirParts) {
    if (!n.enfants.has(p)) {
      const d = document.createElement('details');
      if (zone !== 'project') d.open = true;
      d.append(Object.assign(document.createElement('summary'), { textContent: '📁 ' + p }));
      insererTrie(n, p, { el: d, enfants: new Map() }, appendDirect);
    }
    n = n.enfants.get(p);
    if (!n.enfants) return null;
  }
  if (estDossier) return n;
  const nom = parts.at(-1);
  if (n.enfants.has(nom)) return n.enfants.get(nom);
  const el = Object.assign(document.createElement('div'), {
    className: 'f' + (neuf ? ' neuf' : '') + (zone !== 'project' ? ' est-externe' : ''),
    title: chemin
  });
  const ext = nom.split('.').pop().toLowerCase();
  const dot = Object.assign(document.createElement('span'), { className: 'f-ext' });
  if (EXT_COULEURS[ext]) dot.style.background = EXT_COULEURS[ext];
  const spanNom = Object.assign(document.createElement('span'), { className: 'f-nom', textContent: nom });
  const badge = Object.assign(document.createElement('span'), { className: 'f-badge' });
  el.append(dot, spanNom, badge);
  const f = { el, enfants: null };
  insererTrie(n, nom, f, appendDirect);
  appliquerEtatArbreNoeud(chemin, f);
  if (neuf && zone === 'project') {
    arbreLongueur++;
    majCompteArbre();
  }
  planifierCompactage();
  return f;
}
$('#arbre').addEventListener('click', ev => {
  const row = ev.target && ev.target.closest('.f');
  if (!row || !row.title) return;
  ouvrirFichierParChemin(row.title);
});
function trouver(chemin) {
  if (!racine || !chemin) return null;
  const { parts } = segmentsPourChemin(chemin);
  let n = racine;
  for (const p of parts) {
    n = n && n.enfants && n.enfants.get(p);
  }
  return n || null;
}
function filtrerArbre() {
  const q = ($('#filtre-arbre').value || '').trim().toLowerCase();
  if (!racine) return;
  const marcher = noeud => {
    let visible = false;
    for (const enfant of noeud.enfants.values()) {
      if (enfant.enfants) {
        const ok = marcher(enfant);
        enfant.el.hidden = !ok;
        if ((q || seulementModifies) && ok) enfant.el.open = true;
        if (ok) visible = true;
      } else {
        const chemin = enfant.el.title || '';
        const okTexte = !q || chemin.toLowerCase().includes(q);
        const okMod = !seulementModifies || fichiersTouches.has(chemin);
        const ok = okTexte && okMod;
        enfant.el.hidden = !ok;
        if (ok) visible = true;
      }
    }
    return visible;
  };
  marcher(racine);
}
let filtreArbreTm = null;
$('#filtre-arbre').addEventListener('input', () => { clearTimeout(filtreArbreTm); filtreArbreTm = setTimeout(filtrerArbre, 80); });
function setFiltreArbreModifies(oui, memoriser = true) {
  seulementModifies = !!oui;
  localStorage.setItem('studio_tree_mod', seulementModifies ? '1' : '0');
  if (memoriser) sauverPrefs({ treeModifiedOnly: seulementModifies });
  if ($('#arbre-tous')) $('#arbre-tous').setAttribute('aria-pressed', String(!seulementModifies));
  $('#arbre-modifies').setAttribute('aria-pressed', String(seulementModifies));
  filtrerArbre();
}
if ($('#arbre-tous')) $('#arbre-tous').addEventListener('click', () => setFiltreArbreModifies(false));
$('#arbre-modifies').addEventListener('click', () => setFiltreArbreModifies(true));
$('#arbre-deplier').addEventListener('click', () => { for (const d of $('#arbre').querySelectorAll('details')) d.open = true; });
$('#arbre-replier').addEventListener('click', () => { for (const d of $('#arbre').querySelectorAll('details:not(.relais)')) d.open = false; });

// One count for the badge, the statistics and the note under a cut list ("500+" : the project has more).
function majCompteArbre() {
  const compte = arbreCoupeActuel ? `${arbreLongueur}+` : String(arbreLongueur);
  $('#arbre-compte').textContent = t('ui.studio.files_count', { count: compte });
  $('#stat-fichiers').textContent = compte;
  const note = $('#arbre > p.doux');
  if (note && arbreCoupeActuel) note.textContent = t('ui.studio.tree_truncated', { count: arbreLongueur });
}
// A folder whose only content is another folder is shown on that folder's row ("a/b/c"), not as one more level.
const CHAINE_VISIBLE = 3;
function compacterArbre() {
  if (!racine) return;
  const marcher = (noeud, avant) => {
    for (const [nom, enfant] of noeud.enfants) {
      if (!enfant.enfants) continue;
      if (enfant.isZone) { marcher(enfant, []); continue; }
      const chaine = [...avant, nom];
      const relais = enfant.enfants.size === 1 && !!enfant.enfants.values().next().value.enfants;
      enfant.el.classList.toggle('relais', relais);
      if (relais) enfant.el.open = true;
      const sum = enfant.el.firstChild;
      const txt = '📁 ' + (chaine.length > CHAINE_VISIBLE ? '…/' : '') + chaine.slice(-CHAINE_VISIBLE).join('/');
      if (sum.textContent !== txt) { sum.textContent = txt; sum.title = chaine.join('/'); }
      marcher(enfant, relais ? chaine : []);
    }
  };
  marcher(racine, []);
}
let compactageTm = null;
function planifierCompactage() {
  if (compactageTm) return;
  compactageTm = setTimeout(() => { compactageTm = null; compacterArbre(); }, 60);
}
function construireArbre(liste, coupe) {
  racine = { el: document.createElement('div'), enfants: new Map() };
  for (const c of [...liste].sort((x, y) => x.localeCompare(y))) ajouterFichier(c, false, true);
  $('#arbre').replaceChildren(racine.el);
  arbreCoupeActuel = !!coupe; arbreLongueur = liste.length;
  if (coupe) $('#arbre').append(Object.assign(document.createElement('p'), { className: 'doux' }));
  majCompteArbre();
  compacterArbre();
  if ($('#filtre-arbre').value || seulementModifies) filtrerArbre();
}
// ---- Living Studio: multiplayer autonomous agent cursors, pane focus, progressive folder opening ----
const curseursAgents = new Map();
const reposTimersAgents = new Map();
const fichiersActifsParAgent = new Map();
const focusParSession = new Map();
function majFocusPanneaux() {
  const actifs = new Map();
  for (const { el, couleur } of focusParSession.values()) {
    if (el && el.isConnected) actifs.set(el, couleur || '');
  }
  for (const p of document.querySelectorAll('.pane-focus')) {
    if (!actifs.has(p)) {
      p.classList.remove('pane-focus');
      p.style.removeProperty('--pane-c');
    }
  }
  for (const [el, couleur] of actifs) {
    el.classList.add('pane-focus');
    if (couleur) el.style.setProperty('--pane-c', couleur);
    else el.style.removeProperty('--pane-c');
  }
}
function focusPanneau(el, sessionId = '') {
  const cle = cleCurseur(sessionId);
  if (!el) {
    if (!sessionId) focusParSession.clear();
    else focusParSession.delete(cle);
  } else {
    const sess = sessionId ? infoSession(sessionId) : null;
    focusParSession.set(cle, { el, couleur: sess ? sess.couleur : '' });
  }
  majFocusPanneaux();
}
function cleCurseur(sessionId) {
  if (!sessionId) return '__default__';
  const s = infoSession(sessionId);
  return (s && s.label) || sessionId;
}
const CURSEUR_MODE_ICOS = { nav: '✦', edit: '✏️', read: '📖', search: '🔎', cmd: '⌨️', access: '🔒', think: '✦' };
const CURSEUR_SVG_HTML = `<svg class="agent-fleche" viewBox="0 0 24 24" width="22" height="22">
      <g class="cur-shape cur-shape-nav"><path d="M4 3l7.2 18 2.6-6.7L20.5 11.7 4 3z" fill="currentColor" stroke="#030712" stroke-width="1.5" stroke-linejoin="round"/></g>
      <g class="cur-shape cur-shape-edit"><path d="M8.5 4h7M12 4v16M8.5 20h7" fill="none" stroke="#030712" stroke-width="4.2" stroke-linecap="round"/><path d="M8.5 4h7M12 4v16M8.5 20h7" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"/></g>
      <g class="cur-shape cur-shape-read"><path d="M2.5 12s3.5-6 9.5-6 9.5 6 9.5 6-3.5 6-9.5 6-9.5-6-9.5-6z" fill="currentColor" fill-opacity=".22" stroke="currentColor" stroke-width="1.9" stroke-linejoin="round"/><circle cx="12" cy="12" r="2.8" fill="currentColor"/></g>
      <g class="cur-shape cur-shape-search"><circle cx="10.5" cy="10.5" r="5.5" fill="currentColor" fill-opacity=".2" stroke="currentColor" stroke-width="2"/><path d="M15 15l5 5" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"/></g>
      <g class="cur-shape cur-shape-cmd"><rect x="2.5" y="4.5" width="19" height="15" rx="3" fill="#030712" fill-opacity=".75" stroke="currentColor" stroke-width="1.7"/><path d="M6.5 9.5l3.2 2.5-3.2 2.5M12 14.5h5" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/></g>
      <g class="cur-shape cur-shape-access"><rect x="5" y="10.5" width="14" height="9.5" rx="2.5" fill="currentColor" fill-opacity=".22" stroke="currentColor" stroke-width="1.8"/><path d="M8.5 10.5V7.8a3.5 3.5 0 0 1 7 0v2.7" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/></g>
      <g class="cur-shape cur-shape-think"><path d="M12 2.5l2.2 6.3 6.3 2.2-6.3 2.2L12 19.5l-2.2-6.3-6.3-2.2 6.3-2.2z" fill="currentColor" stroke="#030712" stroke-width="1.2" stroke-linejoin="round"/></g>
    </svg><span class="agent-bulle"><span class="agent-bulle-ico">✦</span><span class="agent-bulle-sess" hidden></span><span class="agent-bulle-txt">Agent</span><span class="agent-bulle-verdict" hidden></span></span>`;
function modeCurseurPourOutil(outil = '') {
  if (/write|edit|delete|move/.test(outil)) return 'edit';
  if (/command|job|run_task/.test(outil)) return 'cmd';
  if (/search_files|find_files/.test(outil)) return 'search';
  if (/request_access/.test(outil)) return 'access';
  if (/read_file|list_directory|get_file_info/.test(outil)) return 'read';
  return 'nav';
}
function obtenirCurseur(sessionId = '') {
  const cont = $('#agent-curseurs');
  if (!cont) return null;
  const cle = cleCurseur(sessionId);
  const sess = sessionId ? infoSession(sessionId) : null;
  let cur = curseursAgents.get(cle);
  if (!cur) {
    cur = document.createElement('div');
    cur.className = 'agent-curseur entree';
    cur.dataset.session = cle;
    cur.dataset.mode = 'nav';
    cur.innerHTML = CURSEUR_SVG_HTML;
    cont.append(cur);
    curseursAgents.set(cle, cur);
    setTimeout(() => cur.classList.remove('entree'), 280);
  }
  const badge = cur.querySelector('.agent-bulle-sess');
  if (sess) {
    cur.style.setProperty('--agent-c', sess.couleur);
    badge.textContent = badgeSessionCourt(sess);
    badge.hidden = false;
  } else {
    cur.style.removeProperty('--agent-c');
    badge.hidden = true;
  }
  return cur;
}
function setCurseurMode(sessionId, mode = 'nav', verdict = '', verdictCls = '') {
  const cur = curseursAgents.get(cleCurseur(sessionId));
  if (!cur) return;
  const m = CURSEUR_MODE_ICOS[mode] ? mode : 'nav';
  cur.dataset.mode = m;
  const ico = cur.querySelector('.agent-bulle-ico');
  if (ico) ico.textContent = CURSEUR_MODE_ICOS[m];
  const v = cur.querySelector('.agent-bulle-verdict');
  if (v) {
    if (verdict) {
      v.textContent = verdict;
      v.className = 'agent-bulle-verdict ' + (verdictCls || 'ok');
      v.hidden = false;
      clearTimeout(cur._verdictTm);
      cur._verdictTm = setTimeout(() => { if (v.isConnected) v.hidden = true; }, 1100);
    } else if (verdict === null) {
      v.hidden = true;
    }
  }
}
let bullesPrevues = false, dernierPassage = 0;
// Labels of the solo view: inside the workspace (never over the bottom bar), none on top of another,
// and only the agent that moved last shows its full sentence.
function rangerBulles() {
  if (bullesPrevues) return;
  bullesPrevues = true;
  requestAnimationFrame(() => {
    bullesPrevues = false;
    const zone = $('#zone-studio'), shell = $('#studio-shell');
    if (!zone || !shell) return;
    const MARGE = 4;
    const zr = zone.getBoundingClientRect(), sr = shell.getBoundingClientRect();
    const cadre = { g: MARGE, d: zr.width - MARGE, h: sr.top - zr.top, b: sr.bottom - zr.top - MARGE };
    const curs = [...curseursAgents.values()]
      .filter(c => c.isConnected && !c.hidden && c.dataset.cx !== undefined && !c.classList.contains('sortie'))
      .sort((a, b) => Number(b.dataset.passage || 0) - Number(a.dataset.passage || 0));
    curs.forEach((c, i) => c.classList.toggle('discret', i > 0));
    const posees = [];
    const places = curs.map(c => {
      const b = c.querySelector('.agent-bulle');
      const l = b.offsetWidth, h = b.offsetHeight, dx0 = b.offsetLeft, dy0 = b.offsetTop;
      const x0 = Number(c.dataset.cx) + dx0, y0 = Number(c.dataset.cy) + dy0;
      const pas = h + MARGE;
      const cotes = [0, -(l + dx0 + MARGE), Math.min(0, cadre.d - l - x0)];
      const hauteurs = [0, -pas, pas, -2 * pas, 2 * pas, -3 * pas, 3 * pas, -4 * pas];
      let choix = null;
      for (const by of hauteurs) {
        for (const bx of cotes) {
          const g = x0 + bx, t0 = y0 + by;
          if (g < cadre.g || g + l > cadre.d || t0 < cadre.h || t0 + h > cadre.b) continue;
          if (posees.some(p => g < p.g + p.l && g + l > p.g && t0 < p.t + p.h && t0 + h > p.t)) continue;
          choix = { bx, by };
          break;
        }
        if (choix) break;
      }
      choix = choix || { bx: cotes[2], by: y0 + h > cadre.b ? -pas : 0 };
      posees.push({ g: x0 + choix.bx, t: y0 + choix.by, l, h });
      return choix;
    });
    curs.forEach((c, i) => {
      c.style.setProperty('--bx', `${Math.round(places[i].bx)}px`);
      c.style.setProperty('--by', `${Math.round(places[i].by)}px`);
      c.classList.add('rangee');
    });
  });
}
function setCurseurClasse(sessionId, cls, actif) {
  const cur = curseursAgents.get(cleCurseur(sessionId));
  if (cur) cur.classList.toggle(cls, actif);
}
function retirerCurseur(cle, delaiMs = 1300) {
  if (!curseursAgents.has(cle) || reposTimersAgents.has(cle)) return;
  reposTimersAgents.set(cle, setTimeout(() => {
    reposTimersAgents.delete(cle);
    const cur = curseursAgents.get(cle);
    if (!cur) return;
    cur.classList.remove('tape', 'pense');
    cur.classList.add('sortie');
    focusParSession.delete(cle);
    majFocusPanneaux();
    setTimeout(() => {
      if (cur.classList.contains('sortie') && curseursAgents.get(cle) === cur) {
        cur.remove();
        curseursAgents.delete(cle);
        if (!curseursAgents.size) focusPanneau(null);
        else rangerBulles();
      }
    }, 240);
  }, delaiMs));
}
function effacerCurseurs() {
  for (const tm of reposTimersAgents.values()) clearTimeout(tm);
  reposTimersAgents.clear();
  curseursAgents.clear();
  focusParSession.clear();
  majFocusPanneaux();
  if ($('#agent-curseurs')) $('#agent-curseurs').replaceChildren();
}
function ondeClic(x, y, couleur = '') {
  const cont = $('#agent-ondes');
  if (!cont) return;
  const o = Object.assign(document.createElement('span'), { className: 'agent-onde' });
  o.style.left = x + 'px'; o.style.top = y + 'px';
  if (couleur) o.style.setProperty('--agent-c', couleur);
  cont.append(o);
  setTimeout(() => o.remove(), 460);
}
function tracerSillageCurseur(cont, prevX, prevY, cx, cy, x, y, couleur = '') {
  if (!cont || !animerActif()) return;
  const pts = [0.22, 0.48, 0.72];
  pts.forEach((t, i) => {
    const u = 1 - t;
    const px = u * u * prevX + 2 * u * t * cx + t * t * x;
    const py = u * u * prevY + 2 * u * t * cy + t * t * y;
    setTimeout(() => {
      if (!cont.isConnected) return;
      const dot = document.createElement('span');
      dot.className = 'agent-sillage';
      dot.style.setProperty('--sx', px.toFixed(1) + 'px');
      dot.style.setProperty('--sy', py.toFixed(1) + 'px');
      if (couleur) dot.style.setProperty('--agent-c', couleur);
      cont.append(dot);
      setTimeout(() => dot.remove(), 320);
    }, i * 32);
  });
}
function animerTrajectoireCurseur(cur, prevX, prevY, x, y, durMs, courbe, trailCont = null, trailColor = '') {
  if (cur._arcAnim) {
    try { cur._arcAnim.cancel(); } catch {}
    cur._arcAnim = null;
  }
  const rx = Math.round(x), ry = Math.round(y);
  if (courbe && typeof cur.animate === 'function') {
    const dx = x - prevX, dy = y - prevY;
    const dist = Math.hypot(dx, dy) || 1;
    let nx = -dy / dist, ny = dx / dist;
    if (ny > 0) { nx = -nx; ny = -ny; }
    const lift = Math.min(38, Math.max(14, dist * 0.095));
    const cx = (prevX + x) * 0.5 + nx * lift;
    const cy = (prevY + y) * 0.5 + ny * lift;
    const bankMax = Math.max(-7, Math.min(7, dx * 0.025));
    const steps = 16;
    const frames = [];
    for (let i = 0; i <= steps; i++) {
      const t = i / steps;
      const u = 1 - t;
      const px = u * u * prevX + 2 * u * t * cx + t * t * x;
      const py = u * u * prevY + 2 * u * t * cy + t * t * y;
      const tilt = bankMax * Math.sin(t * Math.PI);
      frames.push({ transform: `translate3d(${px.toFixed(1)}px, ${py.toFixed(1)}px, 0) rotate(${tilt.toFixed(2)}deg)` });
    }
    if (dist > 155 && trailCont) {
      tracerSillageCurseur(trailCont, prevX, prevY, cx, cy, x, y, trailColor);
    }
    cur.style.transition = 'none';
    cur.style.transform = `translate3d(${rx}px, ${ry}px, 0)`;
    const anim = cur.animate(frames, { duration: durMs, easing: 'cubic-bezier(.22, 1, .36, 1)' });
    cur._arcAnim = anim;
    anim.onfinish = () => {
      if (cur._arcAnim === anim) {
        cur._arcAnim = null;
        if (cur.isConnected) cur.style.removeProperty('transition');
      }
    };
    return;
  }
  cur.style.removeProperty('transition');
  cur.style.setProperty('--cur-dur', durMs + 'ms');
  cur.style.transform = `translate3d(${rx}px, ${ry}px, 0)`;
}
function preparerFrappeColoree(el, html, curseur) {
  const tmp = document.createElement('div');
  tmp.innerHTML = html;
  const segs = [];
  const collect = node => {
    for (let c = node.firstChild; c; c = c.nextSibling) {
      if (c.nodeType === 3) {
        if (c.data.length) {
          segs.push({ tn: c, full: c.data });
          c.data = '';
        }
      } else if (c.nodeType === 1) {
        collect(c);
      }
    }
  };
  collect(tmp);
  const frag = document.createDocumentFragment();
  while (tmp.firstChild) frag.append(tmp.firstChild);
  el.replaceChildren(frag);
  let total = 0;
  for (const s of segs) { s.start = total; total += s.full.length; s.end = total; }
  if (segs.length) segs[0].tn.after(curseur);
  else el.append(curseur);
  let lastSegIdx = 0;
  return {
    total,
    setPos(pos) {
      const clamped = Math.max(0, Math.min(total, pos));
      let activeIdx = 0;
      for (let i = 0; i < segs.length; i++) {
        const s = segs[i];
        if (clamped >= s.end) {
          if (s.tn.data.length !== s.full.length) s.tn.data = s.full;
          activeIdx = i;
        } else if (clamped > s.start) {
          s.tn.data = s.full.slice(0, clamped - s.start);
          activeIdx = i;
        } else {
          if (s.tn.data.length) s.tn.data = '';
        }
      }
      if (segs.length && activeIdx !== lastSegIdx) {
        lastSegIdx = activeIdx;
        segs[activeIdx].tn.after(curseur);
      }
    },
    finish() {
      for (const s of segs) if (s.tn.data.length !== s.full.length) s.tn.data = s.full;
      curseur.remove();
    }
  };
}
function revelerLignesALire(container) {
  if (!container) return;
  for (const el of container.querySelectorAll('.l[data-a-lire="1"]')) {
    delete el.dataset.aLire;
    el.classList.add('ligne-lue');
  }
}
function animerDefilementLecture(scrollBox, linesContainer, lignes, opts = {}) {
  return new Promise(resolve => {
    if (!scrollBox || !linesContainer || !lignes || !lignes.length) { resolve(); return; }
    const first = lignes[0];
    const last = lignes[lignes.length - 1];
    if (!first || !last || !first.isConnected || !last.isConnected) {
      if (opts.revealRead) revelerLignesALire(linesContainer);
      resolve();
      return;
    }
    const speedMult = opts.speedMult || 1;
    const qFactor = opts.qFactor || 1;
    const isCancelled = opts.isCancelled || (() => false);
    const onLine = opts.onLine || null;
    const revealRead = !!opts.revealRead;

    const startY = first.offsetTop;
    const endY = Math.max(startY, last.offsetTop + Math.max(0, last.offsetHeight - 16));
    const travelPx = Math.max(0, endY - startY);
    const baseMs = Math.min(2200, Math.max(520, 320 + lignes.length * 16 + travelPx * 0.35));
    const durMs = Math.max(220, Math.round(baseMs * qFactor * speedMult));

    // Position viewport at the start of the read range before gliding down
    const initTarget = Math.max(0, startY - Math.round(scrollBox.clientHeight * 0.22));
    if (Math.abs(scrollBox.scrollTop - initTarget) > scrollBox.clientHeight * 0.45) {
      scrollBox.scrollTop = initTarget;
    }

    const beam = Object.assign(document.createElement('div'), { className: 'ed-scan-beam' });
    beam.style.opacity = '1';
    beam.style.transform = `translate3d(0, ${startY.toFixed(2)}px, 0)`;
    linesContainer.append(beam);

    let activeLine = null;
    const trailLines = [];
    let lastRevealedIdx = -1;
    let lastTrackTs = 0;
    const t0 = performance.now();
    const cachedClientH = scrollBox.clientHeight;
    const cachedMaxScroll = Math.max(0, scrollBox.scrollHeight - cachedClientH);

    const revealUpTo = targetIdx => {
      if (!revealRead) return;
      for (let i = lastRevealedIdx + 1; i <= targetIdx; i++) {
        const el = lignes[i];
        if (el && el.isConnected && el.dataset.aLire === '1') {
          delete el.dataset.aLire;
          el.classList.add('ligne-lue');
        }
      }
      if (targetIdx > lastRevealedIdx) lastRevealedIdx = targetIdx;
    };

    const cleanup = () => {
      if (activeLine && activeLine.isConnected) activeLine.classList.remove('ligne-scan-lu');
      for (const tl of trailLines) { if (tl && tl.isConnected) tl.classList.remove('ligne-scan-trail'); }
      trailLines.length = 0;
      if (revealRead) revelerLignesALire(linesContainer);
      if (beam.isConnected) beam.remove();
      resolve();
    };

    const step = now => {
      if (isCancelled() || !first.isConnected || !last.isConnected) { cleanup(); return; }
      const raw = Math.min(1, (now - t0) / durMs);
      // Gentle ease-in/out at edges, steady reading velocity across the document body
      const p = raw < 0.08
        ? (raw / 0.08) * (raw / 0.08) * 0.06
        : raw > 0.92
          ? 0.94 + (1 - Math.pow((1 - raw) / 0.08, 2)) * 0.06
          : 0.06 + ((raw - 0.08) / 0.84) * 0.88;

      const posF = p * (lignes.length - 1);
      const idx = Math.min(lignes.length - 1, Math.floor(posF));
      const frac = posF - idx;
      const curLine = lignes[idx];
      const nextLine = lignes[Math.min(lignes.length - 1, idx + 1)];
      const curY = (curLine && curLine.isConnected)
        ? curLine.offsetTop + ((nextLine && nextLine.isConnected ? nextLine.offsetTop : curLine.offsetTop) - curLine.offsetTop) * frac
        : startY + (endY - startY) * p;
      const curScroll = scrollBox.scrollTop;
      const desiredScroll = Math.max(0, Math.min(cachedMaxScroll, curY - cachedClientH * 0.38));

      beam.style.transform = `translate3d(0, ${curY.toFixed(2)}px, 0)`;
      beam.style.opacity = raw < 0.06 ? String((raw / 0.06).toFixed(2)) : raw > 0.92 ? String(((1 - raw) / 0.08).toFixed(2)) : '1';

      // Smoothly scroll the container so the scanned line glides through the reading band
      if (Math.abs(desiredScroll - curScroll) > 1) {
        scrollBox.scrollTop = curScroll + (desiredScroll - curScroll) * 0.28;
      }

      revealUpTo(idx);
      if (curLine && curLine !== activeLine) {
        if (activeLine && activeLine.isConnected) {
          activeLine.classList.remove('ligne-scan-lu');
          activeLine.classList.add('ligne-scan-trail');
          trailLines.push(activeLine);
          while (trailLines.length > 2) {
            const old = trailLines.shift();
            if (old && old.isConnected) old.classList.remove('ligne-scan-trail');
          }
        }
        activeLine = curLine;
        activeLine.classList.remove('ligne-scan-trail');
        activeLine.classList.add('ligne-scan-lu');
      }
      if (onLine && curLine && (now - lastTrackTs >= 90 || raw === 1)) {
        lastTrackTs = now;
        onLine(curLine, idx, lignes.length);
      }

      if (raw < 1) requestAnimationFrame(step);
      else cleanup();
    };
    requestAnimationFrame(step);
  });
}
async function deplacerCurseurVers(el, label, cliquer = false, vite = false, sessionId = '', ratioX = 0.35, suivre = true, garderTape = false, mode = '', durOverride = 0) {
  if (!voirCurseur || !ANIME || !el || ongletActuel !== 'studio' || vueMultiActive) return;
  const zone = $('#zone-studio'), cur = obtenirCurseur(sessionId);
  if (!zone || !cur) return;
  // All layout reads first, then writes: no forced reflow on each agent action.
  const zr = zone.getBoundingClientRect(), er = el.getBoundingClientRect();
  const scrollParent = el.closest('#arbre, #editeur, #terminal');
  const sr = scrollParent ? scrollParent.getBoundingClientRect() : null;
  const shellEl = $('#studio-shell');
  const shellRect = shellEl ? shellEl.getBoundingClientRect() : null;
  const shellTop = shellRect ? shellRect.top : null;
  if (mode) setCurseurMode(sessionId, mode);
  if (!er.width && !er.height) return;
  const cle = cleCurseur(sessionId);
  if (reposTimersAgents.has(cle)) { clearTimeout(reposTimersAgents.get(cle)); reposTimersAgents.delete(cle); }
  cur.hidden = false;
  cur.classList.remove('repos', 'sortie');
  if (!garderTape) cur.classList.remove('tape');
  const txt = cur.querySelector('.agent-bulle-txt');
  if (label && txt && txt.textContent !== label) txt.textContent = label;
  const idx = [...curseursAgents.keys()].indexOf(cle);
  const decalX = curseursAgents.size > 1 ? ((idx % 3) * 16) : 0;
  const decalY = curseursAgents.size > 1 ? ((idx % 3) * 12) : 0;
  let targetTop = er.top + er.height * 0.5;
  if (sr) targetTop = Math.max(sr.top + 12, Math.min(sr.bottom - 12, targetTop));
  const minY = shellTop !== null ? Math.max(8, shellTop - zr.top + 10) : 8;
  const x = Math.max(8, Math.min(zr.width - 48, er.left - zr.left + Math.min(er.width * ratioX, 180) + decalX));
  const maxY = (shellRect ? shellRect.bottom - zr.top : zr.height) - 32;
  const y = Math.max(minY, Math.min(maxY, targetTop - zr.top + decalY));
  if (suivre) {
    const posSig = `${Math.round(x)},${Math.round(y)}|${label || ''}`;
    if (cur.dataset.posSig === posSig && !cliquer) return;
    const hasPrev = cur.dataset.cx !== undefined && cur.dataset.cy !== undefined;
    const prevX = hasPrev ? Number(cur.dataset.cx) : x;
    const prevY = hasPrev ? Number(cur.dataset.cy) : y;
    cur.dataset.cx = String(Math.round(x));
    cur.dataset.cy = String(Math.round(y));
    cur.dataset.posSig = posSig;
    const dist = Math.hypot(x - prevX, y - prevY);
    const rapide = vite || attente.length >= RATTRAPAGE;
    const durMs = dureeCurseur(dist, { profil: 'solo', vite: rapide, vitesse: vitesseStudio, override: durOverride });
    cur.dataset.passage = String(++dernierPassage);
    rangerBulles();
    if (!hasPrev) {
      cur.style.transition = 'none';
      cur.style.transform = `translate3d(${Math.round(x)}px, ${Math.round(y)}px, 0)`;
      cur.classList.add('pret');
      requestAnimationFrame(() => { if (cur.isConnected) cur.style.removeProperty('transition'); });
    } else {
      const sess = sessionId ? infoSession(sessionId) : null;
      animerTrajectoireCurseur(
        cur,
        prevX,
        prevY,
        x,
        y,
        durMs,
        dist > 130 && !rapide && vitesseStudio !== 0 && !durOverride,
        $('#agent-ondes'),
        sess ? sess.couleur : ''
      );
      cur.classList.add('pret');
    }
    if (!rapide && vitesseStudio !== 0) {
      const waitMs = durOverride > 0 ? durMs : (cliquer ? Math.min(220, Math.round(durMs * 0.85)) : Math.min(110, Math.round(durMs * 0.4)));
      await pause(waitMs);
    }
    if (cliquer) {
      const sess = sessionId ? infoSession(sessionId) : null;
      cur.classList.add('clic');
      ondeClic(x, y, sess ? sess.couleur : '');
      if (!rapide && vitesseStudio !== 0) await pause(vit(48, 28));
      cur.classList.remove('clic');
    }
  } else {
    cur.dataset.posSig = `stay|${label || ''}`;
    rangerBulles();
  }
}
function reposerCurseur(sessionId = '') {
  const cibles = sessionId ? [cleCurseur(sessionId)] : [...curseursAgents.keys()];
  for (const cle of cibles) retirerCurseur(cle, 1100);
}
function extraireCheminCible(cible) {
  let s = String(cible || '').trim();
  if (!s) return '';
  const mBatch = /^[a-z_]+\(([^)]+)\)/.exec(s);
  if (mBatch) s = mBatch[1].split(',')[0].trim();
  return s.replace(/:\d+(?:-\d+|\+)?$/, '').replace(/\s+\(\d+\s+(?:ln|edits)\)$/, '').replace(/\s+\[[^\]]+\]$/, '').trim();
}
function synchroniserCurseursActifs(enCours) {
  const anciensFichiers = new Map(fichiersActifsParAgent);
  fichiersActifsParAgent.clear();
  const parSession = new Map();
  for (const a of enCours) {
    const sid = a.sessionId || '';
    const cle = cleCurseur(sid);
    if (!parSession.has(cle)) parSession.set(cle, { sid, a });
    const ch = extraireCheminCible(a.cible);
    if (ch && !ch.startsWith('@') && sid) fichiersActifsParAgent.set(ch, sid);
  }
  if (racine) {
    const aMaj = new Set([...anciensFichiers.keys(), ...fichiersActifsParAgent.keys()]);
    for (const ch of aMaj) {
      if (anciensFichiers.get(ch) === fichiersActifsParAgent.get(ch)) continue;
      const n = trouver(ch);
      if (n && !n.enfants) appliquerEtatArbreNoeud(ch, n);
    }
  }
  const cleReflexion = enReflexion ? cleCurseur(derniereAction.sessionId || '') : '';
  for (const cle of [...curseursAgents.keys()]) {
    if (!parSession.has(cle) && !enJeu && cle !== cleReflexion) {
      const cOld = curseursAgents.get(cle);
      if (cOld) cOld.classList.remove('scrute');
      retirerCurseur(cle, 1200);
    }
  }
  majRadarApercu(enCours);
  const paneArbre = $('#pane-arbre');
  if (paneArbre) {
    const anySearch = enCours.some(a => modeCurseurPourOutil(a.outil) === 'search');
    paneArbre.classList.toggle('en-recherche', anySearch);
  }
  if (!parSession.size || !voirCurseur || !ANIME || ongletActuel !== 'studio' || vueMultiActive) return;
  const cleSceneActive = enJeu ? cleCurseur(derniereAction.sessionId || '') : '';
  for (const { sid, a } of parSession.values()) {
    if (enJeu && (!sid || cleCurseur(sid) === cleSceneActive)) continue;
    const ch = extraireCheminCible(a.cible);
    const mode = modeCurseurPourOutil(a.outil);
    let cibleEl = null;
    let paneEl = null;
    if (mode === 'edit') {
      paneEl = $('#cadre-editeur');
      cibleEl = $('#ed-code .curseur') || $('#ed-code .ligne-active') || $('#ed-titre');
    } else if (mode === 'cmd' && voirTerminal) {
      paneEl = $('#pane-terminal');
      cibleEl = $('#terminal .term-bloc.en-cours') || $('#pane-terminal .onglet');
    } else if (mode === 'search' && voirArbre) {
      paneEl = $('#pane-arbre');
      const n = ch && ch !== '.' ? trouver(ch) : null;
      cibleEl = n ? (n.enfants ? n.el.firstChild : n.el) : $('#filtre-arbre');
    } else if (mode === 'access' && $('#bandeau-acces') && !$('#bandeau-acces').hidden) {
      cibleEl = $('#bandeau-acces');
    } else if (ch && ch !== '.' && racine && voirArbre) {
      const n = trouver(ch);
      if (n) {
        paneEl = $('#pane-arbre');
        cibleEl = n.enfants ? n.el.firstChild : n.el;
      }
    }
    if (!cibleEl && voirArbre && racine) {
      paneEl = $('#pane-arbre');
      cibleEl = $('#filtre-arbre');
    }
    if (!cibleEl) cibleEl = $('#live-statut');
    if (paneEl) focusPanneau(paneEl, sid);
    const nomCourt = ch && ch !== '.' ? ch.split('/').pop() : (a.cible || '');
    const elapsedSec = typeof a.ms === 'number' && a.ms >= 1000 ? Math.round(a.ms / 1000) : 0;
    const suffix = elapsedSec > 0 ? ` · ${elapsedSec}s` : '';
    const lbl = (nomCourt ? `${a.outil} · ${nomCourt}` : a.outil) + suffix;
    const suivrePos = mode !== 'cmd' || !!$('#terminal .term-bloc.en-cours');
    deplacerCurseurVers(cibleEl, lbl, false, true, sid, 0.35, suivrePos, false, mode);
    const curAct = curseursAgents.get(cleCurseur(sid));
    if (curAct) {
      const estAttente = mode === 'search' || mode === 'read' || mode === 'cmd';
      curAct.classList.toggle('scrute', estAttente);
    }
  }
}
async function ouvrirCheminVivant(chemin, labelFichier, vite, sessionId = '', estDossier = false) {
  if (!racine || !voirArbre || !chemin) return null;
  const zone = zonePourChemin(chemin);
  if (chemin === '.' || chemin === './') {
    focusPanneau($('#pane-arbre'), sessionId);
    const cibleRacine = $('#filtre-arbre') || $('#arbre');
    await deplacerCurseurVers(cibleRacine, labelFichier, true, vite, sessionId);
    return cibleRacine;
  }
  let n = trouver(chemin);
  if (!n && (zone !== 'project' || estDossier)) {
    n = ajouterFichier(chemin, true, false, estDossier);
  }
  if (!n) return null;
  focusPanneau($('#pane-arbre'), sessionId);
  const dossiers = [];
  for (let e = n.el.parentElement; e && e !== racine.el; e = e.parentElement) {
    if (e.tagName === 'DETAILS' && !e.open) dossiers.unshift(e);
  }
  const qPause = attente.length >= 6 ? 12 : attente.length >= 2 ? 20 : vit(42, 25);
  for (const d of dossiers) {
    const sum = d.firstElementChild;
    if (sum && !vite && vitesseStudio !== 0 && attente.length < RATTRAPAGE) {
      centrer($('#arbre'), sum);
      await deplacerCurseurVers(sum, t('ui.studio.cursor_open_dir', { dir: sum.textContent.replace(/^📁\s*/, '') }), true, attente.length >= 3, sessionId);
    }
    d.open = true;
    d.classList.add('ouvre-live');
    setTimeout(() => d.classList.remove('ouvre-live'), 450);
    if (!vite && vitesseStudio !== 0 && attente.length < RATTRAPAGE) await pause(qPause);
  }
  const cible = n.enfants ? n.el.firstChild : n.el;
  centrer($('#arbre'), cible);
  await deplacerCurseurVers(cible, labelFichier, true, vite, sessionId);
  return cible;
}

function marquer(chemin, effet, centrerNoeud = true) {
  if (!racine || !chemin) return;
  let n = trouver(chemin);
  if (!n && (effet === 'ecrit' || zonePourChemin(chemin) !== 'project')) {
    n = ajouterFichier(chemin, true);
    if (effet === 'ecrit') effet = 'neuf';
  }
  if (!n) return;
  for (let e = n.el.parentElement; e && e !== racine.el; e = e.parentElement) if (e.tagName === 'DETAILS') e.open = true;
  const cible = n.enfants ? n.el.firstChild : n.el;
  cible.classList.remove('lu', 'ecrit', 'neuf', 'parti');
  requestAnimationFrame(() => { if (cible.isConnected) cible.classList.add(effet); });
  if (!n.enfants) appliquerEtatArbreNoeud(chemin, n);
  if (centrerNoeud) centrer($('#arbre'), cible);
  if (effet === 'parti') setTimeout(() => {
    if (!trouver(chemin)) return;
    n.el.remove();
    const parts = chemin.split('/');
    (trouver(parts.slice(0, -1).join('/')) || racine).enfants.delete(parts.at(-1));
    if (arbreLongueur > 0) {
      arbreLongueur--;
      majCompteArbre();
    }
    planifierCompactage();
  }, 1000);
}

function majOngletsEditeur() {
  const barre = $('#ed-onglets');
  const actifChemin = fichierAffiche ? fichierAffiche.chemin : '';
  const sig = ordreOngletsEd.map(ch => {
    const info = fichiersTouches.get(ch);
    const dirty = ideDrafts.get(ch)?.dirty ? 1 : 0;
    return info ? `${ch}:${info.etat}:${info.existe ? 1 : 0}:${info.plus}:${info.moins}:${info.sessionId || ''}:${dirty}` : ch;
  }).join('|') + '|' + (sessionMetaMap.size >= 2 ? 1 : 0);
  if (barre.dataset.sig === sig) {
    for (const b of barre.children) {
      b.setAttribute('aria-selected', String(b.title === actifChemin));
    }
  } else {
    const prevTabs = new Set([...barre.children].map(el => el.title));
    barre.dataset.sig = sig;
    barre.replaceChildren(...ordreOngletsEd.map(chemin => {
      const info = fichiersTouches.get(chemin);
      const b = document.createElement('button');
      b.type = 'button';
      b.className = 'ed-tab' + (ANIME && prevTabs.size && !prevTabs.has(chemin) ? ' ed-tab-entree' : '');
      b.setAttribute('role', 'tab');
      b.setAttribute('aria-selected', String(actifChemin === chemin));
      b.title = chemin;
      const dot = Object.assign(document.createElement('span'), { className: 'ed-tab-dot' + (!info.existe ? ' del' : info.etat === 'r' ? ' lu' : '') });
      const nom = Object.assign(document.createElement('span'), { className: 'ed-tab-nom', textContent: chemin.split('/').pop() });
      b.append(dot);
      if (info.sessionId && sessionMetaMap.size >= 2) {
        const s = infoSession(info.sessionId);
        if (s) {
          const sp = Object.assign(document.createElement('span'), { className: 'ed-tab-sess', textContent: badgeSessionCourt(s), title: s.label });
          sp.style.setProperty('--sess-c', s.couleur);
          b.append(sp);
        }
      }
      b.append(nom);
      if (ideDrafts.get(chemin)?.dirty) {
        b.append(Object.assign(document.createElement('span'), { className: 'ed-tab-dirty', textContent: '●' }));
      }
      if (info.plus || info.moins) {
        b.append(Object.assign(document.createElement('span'), { className: 'ed-tab-diff', textContent: `+${info.plus}/-${info.moins}` }));
      }
      const closeSp = Object.assign(document.createElement('span'), {
        className: 'ed-tab-close',
        textContent: '×',
        title: t('ui.studio.close_tab')
      });
      closeSp.addEventListener('click', ev => {
        ev.stopPropagation();
        demanderFermetureOnglet(chemin);
      });
      b.append(closeSp);
      b.addEventListener('auxclick', ev => {
        if (ev.button === 1) { ev.preventDefault(); demanderFermetureOnglet(chemin); }
      });
      b.addEventListener('click', () => {
        suivreDirect = ordreOngletsEd[0] === chemin;
        majBoutonSuivre();
        afficherFichierEditeur(info, false);
      });
      return b;
    }));
  }
  if (racine) {
    for (const [ch] of fichiersTouches) { const n = trouver(ch); if (n && !n.enfants) appliquerEtatArbreNoeud(ch, n); }
  }
}

const ligneCode = (o, ext) => construireLigneDiffEl(o, ext, false);
function majStatsDiff(plus, moins) {
  appliquerStatsDiffEl($('#ed-stats'), plus, moins, true);
}
const SCENE_CHUNK_LINES = 300;
function formaterTailleOctets(n) {
  const v = Number(n) || 0;
  if (v < 1024) return `${v} ${t('ui.unit.b')}`;
  if (v < 1048576) return `${(v / 1024).toFixed(1)} ${t('ui.unit.kb')}`;
  return `${(v / 1048576).toFixed(1)} ${t('ui.unit.mb')}`;
}
function raisonTexteStudio(e) {
  if (e.erreur) return t('ui.studio.unreadable', { err: e.erreur });
  if (!e.existe || e.raison === 'missing') return t('ui.studio.deleted_body');
  if (e.raison === 'secret') return t('ui.studio.hidden_secret');
  if (e.raison === 'binary') return t('ui.studio.hidden_binary', { size: formaterTailleOctets(e.taille) });
  if (e.raison === 'dir') return t('ui.studio.hidden_dir');
  return t('ui.studio.not_shown');
}
async function chargerFenetreFichier(e, offset = 1, limit = SCENE_CHUNK_LINES, port = 0) {
  const base = `path=${encodeURIComponent(e.chemin)}&offset=${Math.max(1, offset)}&limit=${Math.max(1, limit)}`;
  const qs = port ? `?${base}&port=${encodeURIComponent(port)}` : mcpQuery(base);
  const fetched = await api('scene-file' + qs).catch(() => null);
  if (!fetched) return null;
  if (fetched.ok && Array.isArray(fetched.lignesHtml)) {
    e.raison = '';
    e.erreur = '';
    if (typeof fetched.taille === 'number') e.taille = fetched.taille;
    if (fetched.totalLignes !== undefined) e.totalLignes = fetched.totalLignes;
    if (typeof fetched.texte === 'string' && fetched.texte.length <= 49152) e.apres = fetched.texte;
    return fetched;
  }
  if (fetched.raison) e.raison = fetched.raison;
  if (fetched.erreur) e.erreur = fetched.erreur;
  if (typeof fetched.taille === 'number') e.taille = fetched.taille;
  if (fetched.existe === false) e.existe = false;
  return fetched;
}
function creerBarreChunk(e, dir) {
  const btn = document.createElement('button');
  btn.type = 'button';
  btn.className = 'ed-chunk-bar';
  btn.dataset.dir = dir;
  if (dir === 'prev') {
    const start = e.winDebut || 1;
    const count = Math.min(SCENE_CHUNK_LINES, Math.max(1, start - 1));
    btn.textContent = t('ui.studio.load_prev', { count, line: start });
  } else {
    const fin = e.winFin || (e.lignesHtml ? e.lignesHtml.length : 0);
    const total = e.totalLignes ? ` / ${e.totalLignes}` : '';
    const count = e.totalLignes ? Math.min(SCENE_CHUNK_LINES, Math.max(1, e.totalLignes - fin)) : SCENE_CHUNK_LINES;
    btn.textContent = t('ui.studio.load_next', { count, line: fin, total });
  }
  btn.addEventListener('click', () => chargerChunkEditeur(e, dir, true));
  return btn;
}
async function chargerChunkEditeur(e, dir, dire = false) {
  if (!e || e.loadingChunk || fichierAffiche !== e) return;
  if (dir === 'prev' && !e.hasPrev) return;
  if (dir === 'next' && !e.hasMore) return;
  const code = $('#ed-code'), boite = $('#editeur');
  const bar = code.querySelector(`.ed-chunk-bar[data-dir="${dir}"]`);
  if (bar) { bar.disabled = true; bar.textContent = t('ui.studio.loading_chunk'); }
  e.loadingChunk = true;
  try {
    const curStart = e.winDebut || 1;
    const curEnd = e.winFin || (curStart + (e.lignesHtml ? e.lignesHtml.length : 0) - 1);
    const reqOffset = dir === 'prev' ? Math.max(1, curStart - SCENE_CHUNK_LINES) : curEnd + 1;
    const reqLimit = dir === 'prev' ? (curStart - reqOffset) : SCENE_CHUNK_LINES;
    if (reqLimit <= 0) { if (dir === 'prev') e.hasPrev = false; return; }
    const fetched = await chargerFenetreFichier(e, reqOffset, reqLimit);
    if (fichierAffiche !== e) return;
    if (!fetched || !fetched.ok || !Array.isArray(fetched.lignesHtml)) {
      bar?.replaceWith(creerBarreChunk(e, dir));
      if (dire) toast(t('ui.err.request_failed'), true);
      return;
    }
    const debutLu = Number(e.debut) || 0;
    const finLu = Number(e.fin) || (debutLu ? debutLu + 25 : 0);
    const lectureEnCours = !!code.querySelector('.l[data-a-lire="1"]');
    const newLines = fetched.lignesHtml;
    const frag = document.createDocumentFragment();
    for (let i = 0; i < newLines.length; i++) {
      const num = fetched.debut + i;
      const d = document.createElement('div');
      const estLue = debutLu > 0 && num >= debutLu && num <= finLu;
      d.className = 'l' + (estLue && !lectureEnCours ? ' ligne-lue' : '');
      if (estLue && lectureEnCours) d.dataset.aLire = '1';
      d.dataset.n = num;
      d.innerHTML = newLines[i];
      frag.append(d);
    }
    if (dir === 'prev') {
      const prevHeight = boite.scrollHeight;
      const prevTop = boite.scrollTop;
      e.lignesHtml = newLines.concat(e.lignesHtml || []);
      e.winDebut = fetched.debut;
      e.hasPrev = !!fetched.hasPrev;
      if (bar) {
        bar.after(frag);
        if (e.hasPrev) {
          bar.replaceWith(creerBarreChunk(e, 'prev'));
        } else {
          bar.remove();
        }
      } else {
        code.prepend(frag);
      }
      boite.scrollTop = prevTop + (boite.scrollHeight - prevHeight);
    } else {
      e.lignesHtml = (e.lignesHtml || []).concat(newLines);
      e.winFin = fetched.fin;
      e.hasMore = !!fetched.hasMore;
      if (bar) {
        bar.before(frag);
        if (e.hasMore) {
          bar.replaceWith(creerBarreChunk(e, 'next'));
        } else {
          bar.remove();
        }
      } else {
        code.append(frag);
      }
    }
  } finally {
    e.loadingChunk = false;
  }
}
$('#editeur').addEventListener('scroll', () => {
  const e = fichierAffiche;
  if (!e || e.loadingChunk || !Array.isArray(e.lignesHtml)) return;
  if (modeEditeur !== 'code' && e.etat !== 'r') return;
  const boite = $('#editeur');
  if (e.hasMore && (boite.scrollHeight - boite.scrollTop - boite.clientHeight) < 220) {
    chargerChunkEditeur(e, 'next');
  } else if (e.hasPrev && boite.scrollTop < 140) {
    chargerChunkEditeur(e, 'prev');
  }
}, { passive: true });

async function afficherFichierEditeur(e, animer, opts = {}) {
  const differeLecture = !!(opts && opts.differeLecture);
  const pourLecture = !!(opts && (opts.pourLecture || opts.differeLecture));
  const precedentChemin = fichierAffiche ? fichierAffiche.chemin : '';
  fichierAffiche = e;
  if (typeof majBoutonsModeApercu === 'function') {
    majBoutonsModeApercu();
    if (estFichierPrevisualisable(e.chemin) && (apercuMode === 'file' || (apercuMode === 'auto' && !apercuCapture && !apercuDevUrl))) {
      rendreApercuAdaptatif(false);
    }
  }
  $('#ed-vide').hidden = true;
  $('#ed-copier').disabled = e.avant === null && e.apres === null && !e.ops && !e.lignesHtml && (!e.existe || !!e.raison);
  if ($('#ed-copier-chemin')) $('#ed-copier-chemin').disabled = !e.chemin;
  if ($('#ed-ouvrir-os')) $('#ed-ouvrir-os').disabled = !e.chemin || !e.existe;
  const btnUndo = $('#ed-annuler');
  if (btnUndo) { btnUndo.hidden = !e.changeId; btnUndo.dataset.changeId = e.changeId ? String(e.changeId) : ''; }
  majOngletsEditeur();
  const titre = $('#ed-titre'), code = $('#ed-code'), boite = $('#editeur'), ext = e.chemin.split('.').pop().toLowerCase();
  if (precedentChemin !== e.chemin) pulseElement(code, 'ed-code-entree', 220);
  const sessBadgeEl = $('#ed-sess-badge');
  if (sessBadgeEl) {
    if (e.sessionId && sessionMetaMap.size >= 2) {
      sessBadgeEl.innerHTML = badgeSessionHtml(e.sessionId);
      sessBadgeEl.hidden = false;
    } else {
      sessBadgeEl.hidden = true;
      sessBadgeEl.innerHTML = '';
    }
  }
  appliquerBadgeModeEditeur($('#ed-badge'), e.etat);
  titre.textContent = `${e.outil} → ${e.chemin}${e.existe ? '' : t('ui.studio.deleted_tag')}`; titre.className = 'actif';
  const debutLuInit = Number(e.debut) || 0;
  const horsFenetre = Array.isArray(e.lignesHtml) && debutLuInit > 0
    && (debutLuInit < (e.winDebut || 1) || debutLuInit > (e.winFin || e.lignesHtml.length));
  if ((e.avant === null && e.apres === null && !e.ops && !e.lignesHtml) || (horsFenetre && (modeEditeur === 'code' || e.etat === 'r'))) {
    if (e.existe) {
      const targetOffset = debutLuInit > 0 ? Math.max(1, debutLuInit - 40) : 1;
      const fetched = await chargerFenetreFichier(e, targetOffset, SCENE_CHUNK_LINES);
      if (fichierAffiche !== e) return null;
      if (fetched && fetched.ok && Array.isArray(fetched.lignesHtml)) {
        e.lignesHtml = fetched.lignesHtml;
        e.winDebut = fetched.debut || 1;
        e.winFin = fetched.fin || (e.winDebut + e.lignesHtml.length - 1);
        e.hasPrev = !!fetched.hasPrev;
        e.hasMore = !!fetched.hasMore;
        $('#ed-copier').disabled = false;
      }
    }
    if (e.avant === null && e.apres === null && !e.ops && !e.lignesHtml) {
      majStatsDiff(0, 0);
      $('#reperes').replaceChildren();
      $('#ed-copier').disabled = true;
      code.replaceChildren(e.existe && IMAGE_STUDIO.test(e.chemin) ? imageStudio(e.chemin) : Object.assign(document.createElement('div'), {
        className: 'l saut' + (e.raison === 'binary' ? ' studio-binary-notice' : ''),
        textContent: raisonTexteStudio(e)
      }));
      return;
    }
  }
  majStatsDiff(e.plus, e.moins);
  if (typeof syncIdePourFichier === 'function') {
    const ideHandled = await syncIdePourFichier(e, animer);
    if (ideHandled) return null;
  }

  // Clean full code mode (explicit Code view, Read-only file preview, or active read animation)
  if ((modeEditeur === 'code' || e.etat === 'r' || pourLecture) && !animer) {
    if (!e.lignesHtml && e.apres === null && e.avant === null && e.existe) {
      const targetOffset = debutLuInit > 0 ? Math.max(1, debutLuInit - 40) : 1;
      const fetched = await chargerFenetreFichier(e, targetOffset, SCENE_CHUNK_LINES);
      if (fichierAffiche !== e) return null;
      if (fetched && fetched.ok && Array.isArray(fetched.lignesHtml)) {
        e.lignesHtml = fetched.lignesHtml;
        e.winDebut = fetched.debut || 1;
        e.winFin = fetched.fin || (e.winDebut + e.lignesHtml.length - 1);
        e.hasPrev = !!fetched.hasPrev;
        e.hasMore = !!fetched.hasMore;
        $('#ed-copier').disabled = false;
      }
    }
    const debutLu = Number(e.debut) || 0;
    const finLu = Number(e.fin) || (debutLu ? debutLu + 25 : 0);
    const marquerToutLu = pourLecture && debutLu === 0;
    const frag = document.createDocumentFragment();
    let premiereLue = null;
    if (Array.isArray(e.lignesHtml)) {
      if (e.hasPrev) frag.append(creerBarreChunk(e, 'prev'));
      const built = construireFragmentCodeLignes({
        lignesHtml: e.lignesHtml,
        baseNum: e.winDebut || 1,
        debut: debutLu,
        fin: finLu,
        marquerToutLu,
        marquerMax: 160,
        differeLecture,
      });
      premiereLue = built.premiereLue;
      frag.append(built.frag);
      if (e.hasMore) frag.append(creerBarreChunk(e, 'next'));
    } else {
      const built = construireFragmentCodeLignes({
        texte: e.existe ? (e.apres ?? '') : (e.avant ?? ''),
        ext,
        maxLines: 2000,
        debut: debutLu,
        fin: finLu,
        marquerToutLu,
        marquerMax: 160,
        differeLecture,
      });
      premiereLue = built.premiereLue;
      frag.append(built.frag);
    }
    code.replaceChildren(frag);
    $('#reperes').replaceChildren();
    majHunks();
    if (premiereLue) centrer(boite, premiereLue, true);
    else boite.scrollTop = 0;
    if ($('#ed-recherche') && !$('#ed-recherche').hidden && $('#ed-recherche-input').value.trim()) lancerRechercheEditeur();
    return premiereLue;
  }

  let ops = e.ops;
  if (!Array.isArray(ops)) {
    const diff = diffLignes(e.avant ?? '', e.apres ?? '');
    ops = fenetre(diff, CONTEXTE);
    e.ops = ops;
  }
  if (!e._intraDone && Array.isArray(ops)) {
    enrichirOpsDiffIntra(ops);
    e._intraDone = true;
  }
  const replaySpeed = Number(opts && opts.replaySpeed) > 0 ? Number(opts.replaySpeed) : 0;
  const isCancelled = typeof (opts && opts.isCancelled) === 'function' ? opts.isCancelled : null;
  const vite = !animer || (vitesseStudio === 0 && !replaySpeed);
  const lignes = ops.map(o => ({ o, type: opType(o), text: opText(o), el: ligneCode(o, ext) }));
  const fragOps = document.createDocumentFragment();
  for (const l of lignes) {
    if (!vite && l.type === '+') l.el.classList.add('a-ecrire');
    fragOps.append(l.el);
  }
  code.replaceChildren(fragOps);
  const retirees = lignes.filter(l => l.type === '-').map(l => l.el), ajouts = lignes.filter(l => l.type === '+');
  const premier = retirees[0] || (ajouts[0] && ajouts[0].el); if (premier && (vite || retirees.length)) centrer(boite, premier, animer);
  poserReperes(lignes.map(l => l.type), lignes.map(l => l.el));
  majHunks();
  if (vite) {
    if (animer) retirees.forEach(l => l.remove());
    ajouts.forEach(l => {
      l.el.innerHTML = htmlLigneDiff(l.o, ext, '+');
    });
    const visibles = [...code.children];
    poserReperes(visibles.map(el => el.classList.contains('plus') ? '+' : el.classList.contains('moins') ? '-' : ' '), visibles);
    majHunks();
    return ajouts[0] ? ajouts[0].el : premier;
  }
  const totalChars = ajouts.reduce((s, l) => s + l.text.length + 1, 0);
  const queueLen = replaySpeed ? 0 : attente.length;
  const queueFactor = queueLen >= 8 ? 0.25 : queueLen >= 4 ? 0.48 : queueLen >= 2 ? 0.72 : 1;
  const speedMult = replaySpeed ? Math.max(0.18, Math.min(2, 1 / replaySpeed)) : vit(1, 0.48);
  const rawBudget = Math.min(1350, Math.max(240, 180 + totalChars * 2.8)) * queueFactor * speedMult;
  const duree = Math.max(replaySpeed ? 80 : 160, Math.min(1800, rawBudget));
  if (retirees.length) {
    if (e.sessionId !== undefined) {
      await deplacerCurseurVers(retirees[0], `${t('ui.studio.cursor_edit', { file: e.chemin.split('/').pop() })} -${retirees.length}`, false, true, e.sessionId || '', 0.28, true, true, 'edit');
    }
    if (fichierAffiche !== e || (isCancelled && isCancelled())) return null;
    const delPause = Math.max(20, Math.round(120 * queueFactor * speedMult));
    await pause(delPause);
    if (fichierAffiche !== e || (isCancelled && isCancelled())) return null;
    const effaceDur = Math.max(60, Math.round(250 * queueFactor * speedMult));
    const stagger = retirees.length > 1 ? Math.min(20, Math.round((130 * speedMult) / retirees.length)) : 0;
    retirees.forEach((l, i) => {
      l.style.setProperty('--efface-dur', effaceDur + 'ms');
      l.style.setProperty('--efface-delay', (i * stagger) + 'ms');
      l.classList.add('efface');
    });
    await pause(effaceDur + (retirees.length - 1) * stagger + 24);
    if (fichierAffiche !== e || (isCancelled && isCancelled())) return null;
    retirees.forEach(l => l.remove());
  }
  // Frame-rate independent typing speed (chars/ms), identical on 60Hz, 144Hz, and 240Hz displays
  const charsPerMs = Math.max(0.06, totalChars / duree);
  const curseur = Object.assign(document.createElement('span'), { className: 'curseur' });
  const nomCourt = e.chemin.split('/').pop();
  const lblFrappe = e.etat === 'n' ? t('ui.studio.cursor_create', { file: nomCourt }) : t('ui.studio.cursor_edit', { file: nomCourt });
  let derniereLigneSuivie = null;
  let lastCaretTrack = 0;
  const animStart = performance.now();
  code.classList.add('en-frappe');
  const edProg = $('#ed-progress'), edProgFill = $('#ed-progress-fill');
  if (edProg && ajouts.length) { edProg.hidden = false; if (edProgFill) edProgFill.style.transform = 'scaleX(0.05)'; }
  let doneLines = 0;
  try {
    for (let idx = 0; idx < ajouts.length; idx++) {
      const { o, text, el } = ajouts[idx];
      if (fichierAffiche !== e || (isCancelled && isCancelled())) { curseur.remove(); el.classList.remove('ligne-active'); return; }
      const htmlLigne = htmlLigneDiff(o, ext, '+');
      if (performance.now() - animStart > duree + 160 || (!replaySpeed && attente.length >= RATTRAPAGE)) {
        const restant = ajouts.length - idx;
        const parFrame = Math.max(3, Math.ceil(restant / 4));
        for (let k = idx; k < ajouts.length; k += parFrame) {
          if (fichierAffiche !== e || (isCancelled && isCancelled())) { curseur.remove(); return; }
          const finLot = Math.min(ajouts.length, k + parFrame);
          for (let j = k; j < finLot; j++) {
            const it = ajouts[j];
            it.el.classList.remove('a-ecrire');
            it.el.innerHTML = htmlLigneDiff(it.o, ext, '+');
            it.el.classList.remove('ligne-active');
            doneLines++;
          }
          const dernierEl = ajouts[finLot - 1].el;
          pulseElement(dernierEl, 'ligne-ecrite', 480);
          centrer(boite, dernierEl, false);
          if (edProgFill && ajouts.length) edProgFill.style.transform = `scaleX(${Math.min(1, doneLines / ajouts.length).toFixed(3)})`;
          if (finLot < ajouts.length) await new Promise(requestAnimationFrame);
        }
        break;
      }
      el.classList.remove('a-ecrire');
      el.classList.add('ligne-active');
      const stepper = preparerFrappeColoree(el, htmlLigne, curseur);
      centrer(boite, el);
      let needTrack = el !== derniereLigneSuivie && e.sessionId !== undefined;
      if (needTrack) derniereLigneSuivie = el;
      if (stepper.total > 0) {
        let pos = 0;
        let lastFrame = performance.now();
        while (pos < stepper.total) {
          await new Promise(requestAnimationFrame);
          if (fichierAffiche !== e || (isCancelled && isCancelled())) { curseur.remove(); el.classList.remove('ligne-active'); return; }
          const now = performance.now();
          // Read cursor geometry at the start of rAF (before mutating DOM) to avoid forced synchronous layout
          if ((needTrack || now - lastCaretTrack >= 95) && e.sessionId !== undefined) {
            needTrack = false;
            lastCaretTrack = now;
            deplacerCurseurVers(curseur, `${lblFrappe} :${o.n}`, false, true, e.sessionId || '', 0.5, true, true, 'edit');
          }
          const dt = Math.min(64, Math.max(4, now - lastFrame));
          lastFrame = now;
          pos = Math.min(stepper.total, pos + Math.max(1, Math.round(charsPerMs * dt)));
          stepper.setPos(pos);
          if (edProgFill && ajouts.length) {
            const frac = Math.max(0.04, Math.min(1, (doneLines + pos / stepper.total) / ajouts.length));
            edProgFill.style.transform = `scaleX(${frac.toFixed(3)})`;
          }
          if (now - animStart > duree + 180) { stepper.setPos(stepper.total); break; }
        }
      }
      stepper.finish();
      el.classList.remove('ligne-active');
      pulseElement(el, 'ligne-ecrite', 660);
      doneLines++;
      if (edProgFill && ajouts.length) edProgFill.style.transform = `scaleX(${Math.min(1, doneLines / ajouts.length).toFixed(3)})`;
    }
  } finally {
    code.classList.remove('en-frappe');
    curseur.remove();
    if (edProg) edProg.hidden = true;
    if (edProgFill) edProgFill.style.transform = 'scaleX(0)';
  }
  const restantes = [...code.children]; poserReperes(restantes.map(el => el.classList.contains('plus') ? '+' : ' '), restantes);
  majHunks();
  if ($('#ed-recherche') && !$('#ed-recherche').hidden && $('#ed-recherche-input').value.trim()) lancerRechercheEditeur();
  return ajouts.at(-1)?.el || premier;
}
function ajouterFil(ico, titre, metaHtml, onClick) {
  const liste = $('#fil-liste');
  const now = Date.now();
  const sig = `${ico}|${titre}|${metaHtml || ''}`;
  if (dernierFilEl && dernierFilEl.isConnected && sig === dernierFilSig && (now - dernierFilTs) < 2500) {
    dernierFilCount++;
    dernierFilTs = now;
    let dup = dernierFilEl.querySelector('.fil-dup-count');
    if (!dup) {
      dup = document.createElement('span');
      dup.className = 'fil-dup-count';
      const l1 = dernierFilEl.querySelector('.fil-ligne');
      if (l1) l1.insertBefore(dup, l1.lastChild);
    }
    if (dup) dup.textContent = `x${dernierFilCount}`;
    return;
  }
  nbFil++;
  $('#fil-compte').textContent = String(nbFil);
  if (!tourCourantEl || now - dernierTourTs > 4500) {
    nbTours++;
    tourCourantCount = 1;
    tourCourantEl = document.createElement('div');
    tourCourantEl.className = 'fil-tour';
    tourCourantEl.textContent = t('ui.studio.turn_label', { n: nbTours, count: 1 });
    liste.prepend(tourCourantEl);
  } else {
    tourCourantCount++;
    tourCourantEl.textContent = t('ui.studio.turn_label', { n: nbTours, count: tourCourantCount });
  }
  dernierTourTs = now;
  const item = Object.assign(document.createElement('div'), { className: 'fil-item' + (onClick ? ' cliquable' : '') });
  const ic = Object.assign(document.createElement('span'), { className: 'fil-ico', textContent: ico });
  const corps = Object.assign(document.createElement('div'), { className: 'fil-corps' });
  const l1 = Object.assign(document.createElement('div'), { className: 'fil-ligne' });
  l1.append(
    Object.assign(document.createElement('span'), { className: 'fil-titre', textContent: titre, title: titre }),
    Object.assign(document.createElement('span'), { className: 'fil-heure', textContent: new Date().toLocaleTimeString().slice(0, 8) })
  );
  corps.append(l1);
  if (metaHtml) {
    const m = Object.assign(document.createElement('div'), { className: 'fil-meta' });
    m.innerHTML = metaHtml;
    corps.append(m);
  }
  item.append(ic, corps);
  if (onClick) item.addEventListener('click', onClick);
  tourCourantEl.after(item);
  dernierFilSig = sig;
  dernierFilTs = now;
  dernierFilEl = item;
  dernierFilCount = 1;
  while (liste.childElementCount > FIL_MAX) liste.lastChild.remove();
}
// The file's own name stays readable in a narrow column; its folder follows in the second line.
const parRecence = (a, b) => (Number(b.changeId) || 0) - (Number(a.changeId) || 0);
const dossierDe = chemin => chemin.slice(0, Math.max(0, chemin.lastIndexOf('/')));
function majListeChangements() {
  const cont = $('#chg-liste'), cpt = $('#chg-compte');
  if (!cont) return;
  const mods = [...fichiersTouches.values()].filter(f => f.etat !== 'r').sort(parRecence);
  if (cpt) cpt.textContent = String(mods.length);
  cont.replaceChildren(...mods.map(info => {
    const row = Object.assign(document.createElement('div'), { className: 'chg-item', title: [info.chemin, info.outil].filter(Boolean).join(' · ') });
    const left = Object.assign(document.createElement('div'), { className: 'chg-item-info' });
    left.append(Object.assign(document.createElement('span'), { className: 'chg-item-nom', textContent: info.chemin.split('/').pop() }));
    const meta = Object.assign(document.createElement('div'), { className: 'chg-item-meta' });
    const stats = (info.plus || info.moins) ? `<span class="diff-plus">+${info.plus}</span><span class="diff-moins">−${info.moins}</span>` : '';
    meta.innerHTML = `${info.sessionId ? badgeSessionHtml(info.sessionId) : ''}${stats}<span class="chg-item-dir">${echappeHtml(dossierDe(info.chemin))}</span>`;
    left.append(meta);
    row.append(left);
    if (info.changeId) {
      const b = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.studio.undo_file') });
      b.addEventListener('click', ev => {
        ev.stopPropagation();
        confirmerAction(t('ui.confirm.undo_file', { path: info.chemin }), () => avecChargement(b, async () => {
          const r = await api('mcp-annuler', { id: info.changeId, port: instancePort }).catch(err => ({ ok: false, message: err.message }));
          toast(r.message, !r.ok); await Promise.all([sonder(), sonderScene()]);
        }));
      });
      row.append(b);
    }
    row.addEventListener('click', () => {
      suivreDirect = ordreOngletsEd[0] === info.chemin;
      majBoutonSuivre();
      afficherFichierEditeur(info, false);
    });
    return row;
  }));
}
let tlReplayTimer = null;
let tlReplayActif = false;
let tlReplayVitesse = 1;
let tlReplayGen = 0;
let dureeEtapeMs = 1500;   // at 1x; corrected by each replay really played
let archiveMode = null; // { id, title, createdAt, endedAt, liveBackup }
let savedSessionsList = [];
let sessionsSauveesErreur = '';

function majBarreTimeline() {
  const bar = $('#studio-timeline');
  const rng = $('#tl-range');
  const info = $('#tl-info');
  const btnLive = $('#tl-live');
  const btnPlay = $('#tl-play');
  const btnPrev = $('#tl-prev');
  const btnNext = $('#tl-next');
  const selSpeed = $('#tl-speed');
  const archBadge = $('#tl-archive-badge');
  if (!bar) return;
  const isMulti = vueMultiActive;
  const list = isMulti ? multiTimeline : historiqueScene;
  const rawIdx = isMulti ? multiTimelineIdx : timelineIdx;
  const total = list.length;
  const canScrub = total >= 2;
  const curIdx = total > 0 ? Math.max(0, Math.min(total - 1, rawIdx < 0 ? total - 1 : rawIdx)) : -1;
  const isLast = total === 0 || curIdx >= total - 1;
  const inArchive = !isMulti && !!archiveMode;

  if (rng) {
    rng.max = String(Math.max(0, total - 1));
    rng.value = String(Math.max(0, curIdx));
    rng.disabled = !canScrub;
  }
  if (btnPlay) {
    btnPlay.disabled = !canScrub;
    btnPlay.setAttribute('aria-pressed', String(tlReplayActif));
    btnPlay.textContent = tlReplayActif ? '⏸' : '▶';
    const playTip = tlReplayActif ? t('ui.studio.timeline_pause_title') : t('ui.studio.timeline_play_title');
    btnPlay.dataset.tooltip = playTip;
    btnPlay.setAttribute('aria-label', playTip);
    btnPlay.removeAttribute('title');
  }
  if (btnPrev) btnPrev.disabled = !canScrub || pasSuivant(list, curIdx, -1, tlFiltre) < 0;
  if (btnNext) btnNext.disabled = !canScrub || pasSuivant(list, curIdx, 1, tlFiltre) < 0;
  if (selSpeed) selSpeed.disabled = !canScrub;
  if ($('#film-pop') && !$('#film-pop').hidden) majMenuFilm();

  if (archBadge) {
    archBadge.hidden = !inArchive;
    if (inArchive) {
      const dt = archiveMode.endedAt ? new Date(archiveMode.endedAt).toLocaleString([], { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' }) : '';
      archBadge.textContent = t('ui.studio.archive_badge', { title: archiveMode.title || archiveMode.id }) + (dt ? ` (${dt})` : '');
      archBadge.title = archBadge.textContent;
    }
  }

  const mode = tlReplayActif ? 'playing' : (inArchive ? 'archive' : (isLast ? 'live' : 'replay'));
  bar.dataset.mode = mode;
  majBoutonRewind();
  bar.classList.toggle('is-replay', mode !== 'live');
  bar.classList.toggle('is-playing', tlReplayActif);
  bar.classList.toggle('is-archive', inArchive);

  if (info) {
    if (total === 0) {
      info.textContent = t('ui.studio.timeline_idle');
    } else {
      const snap = list[curIdx];
      const prefix = isMulti && snap && snap.folder ? `[${snap.folder}] ` : '';
      info.textContent = `${t('ui.studio.timeline_step', { cur: curIdx + 1, total })}${snap && snap.label ? ` · ${prefix}${snap.label}` : ''}${snap && snap.perdu ? ` · ${t('ui.studio.tl_content_lost')}` : ''}`;
    }
    info.title = info.textContent;
  }
  if (btnLive) {
    btnLive.setAttribute('aria-pressed', String(!inArchive && isLast && !tlReplayActif));
    btnLive.textContent = inArchive
      ? t('ui.studio.archive_back_live')
      : (tlReplayActif
        ? t('ui.studio.timeline_playing')
        : (isLast ? t('ui.studio.timeline_live') : t('ui.studio.timeline_replay')));
  }
}

function arreterReplay(majUi = true) {
  tlReplayGen += 1;
  if (tlReplayTimer) {
    clearTimeout(tlReplayTimer);
    tlReplayTimer = null;
  }
  const etaitActif = tlReplayActif;
  tlReplayActif = false;
  if (etaitActif) setCurseurClasse('', 'tape', false);
  if (filmerReplayActif && film && film.state !== 'inactive') {
    filmerReplayActif = false;
    try { film.stop(); } catch {}
  }
  if (majUi && (etaitActif || $('#studio-timeline'))) majBarreTimeline();
}

async function pauseReplay(ms, gen, expectedMulti = false) {
  const speed = Number(tlReplayVitesse) > 0 ? Number(tlReplayVitesse) : 1;
  let reste = Math.max(25, Math.round(ms / speed));
  while (reste > 0) {
    if (!tlReplayActif || gen !== tlReplayGen || vueMultiActive !== expectedMulti) return false;
    const avant = Date.now();
    await pause(Math.min(40, reste));
    // A paused recording holds the replay too, otherwise its steps would be missing from the video.
    if (!(filmerReplayActif && film && film.state === 'paused')) reste -= Math.max(1, Date.now() - avant);
  }
  return tlReplayActif && gen === tlReplayGen && vueMultiActive === expectedMulti;
}

async function rejouerCmdAnimee(snap, gen) {
  const estAnnule = () => !tlReplayActif || gen !== tlReplayGen || vueMultiActive;
  const speed = Number(tlReplayVitesse) > 0 ? Number(tlReplayVitesse) : 1;
  const sid = snap.sessionId || '';
  const commande = snap.commande || snap.label || '';
  const okCmd = snap.ok !== false;
  majCarteSpatiale('project', commande, sid);
  if (!voirTerminal) $('#toggle-terminal')?.click();
  const term = $('#terminal');
  if (!term) return;
  focusPanneau($('#pane-terminal'), sid);
  const fullCmd = '$ ' + commande;
  const blocs = [...term.querySelectorAll('.term-bloc')];
  let bloc = blocs.find(b => {
    const inv = b.querySelector('.invite');
    return inv && inv.textContent === fullCmd;
  }) || null;
  if (!bloc) {
    bloc = Object.assign(document.createElement('div'), { className: 'term-bloc' });
    bloc.dataset.ok = okCmd ? '1' : '0';
    const entete = Object.assign(document.createElement('div'), { className: 'term-entete' });
    const invite = Object.assign(document.createElement('span'), { className: 'invite' + (okCmd ? '' : ' rate'), textContent: fullCmd });
    const badge = Object.assign(document.createElement('span'), { className: 'term-badge ' + (okCmd ? 'ok' : 'ko'), textContent: okCmd ? 'OK' : 'ERR' });
    const corps = Object.assign(document.createElement('div'), { className: 'term-sortie' });
    entete.append(invite, badge);
    bloc.append(entete, corps);
    term.append(bloc);
  }
  const invite = bloc.querySelector('.invite');
  const corps = bloc.querySelector('.term-sortie');
  bloc.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
  pulseElement(bloc, 'term-entree', 260);
  await deplacerCurseurVers(bloc, `${t('ui.studio.cursor_cmd')} · ${commande.slice(0, 28)}`, false, false, sid, 0.25, true, false, 'cmd');
  if (estAnnule()) return;
  setCurseurClasse(sid, 'tape', true);
  try {
    if (invite) {
      invite.classList.add('en-saisie');
      const step = Math.max(2, Math.ceil(fullCmd.length / 18));
      const dChar = Math.max(3, Math.round(9 / speed));
      for (let i = 1; i <= fullCmd.length; i += step) {
        if (estAnnule()) { invite.textContent = fullCmd; break; }
        invite.textContent = fullCmd.slice(0, i);
        await pause(dChar);
      }
      invite.textContent = fullCmd;
      invite.classList.remove('en-saisie');
    }
    if (estAnnule()) return;
    if (corps && snap.sortie !== undefined) {
      const sortie = String(snap.sortie || '').replace(/\s+$/, '').split('\n');
      corps.replaceChildren();
      if (sortie.length > 35) {
        const frag = document.createDocumentFragment();
        for (const l of sortie) frag.append(Object.assign(document.createElement('div'), { textContent: l }));
        corps.append(frag);
      } else {
        const delai = Math.max(4, Math.round(Math.min(16, 260 / Math.max(1, sortie.length)) / speed));
        for (const l of sortie) {
          if (estAnnule()) { corps.replaceChildren(...sortie.map(x => Object.assign(document.createElement('div'), { textContent: x }))); break; }
          corps.append(Object.assign(document.createElement('div'), { className: 'neuf', textContent: l }));
          term.scrollTop = term.scrollHeight;
          await pause(delai);
        }
      }
      term.scrollTop = term.scrollHeight;
    }
    pulseElement(bloc, okCmd ? 'term-ok' : 'term-ko', 660);
    if (snap.devUrl) {
      apercuDevUrl = snap.devUrl;
      rendreApercuAdaptatif(true);
    }
    setCurseurMode(sid, 'cmd', okCmd ? '✓' : '✗', okCmd ? 'ok' : 'ko');
  } finally {
    setCurseurClasse(sid, 'tape', false);
  }
}

async function rejouerEtapeAnimee(snap, gen) {
  const estAnnule = () => !tlReplayActif || gen !== tlReplayGen || vueMultiActive;
  if (!snap || estAnnule()) return;
  const speed = Number(tlReplayVitesse) > 0 ? Number(tlReplayVitesse) : 1;
  const sid = snap.sessionId || '';

  if (snap.type === 'ecrit') {
    const cibleEntree = snap.entree || null;
    if (!cibleEntree) return;
    const chemin = snap.chemin || cibleEntree.chemin;
    const nomCourt = chemin.split('/').pop();
    const existe = snap.existe !== undefined ? snap.existe : cibleEntree.existe !== false;
    const lbl = !existe ? t('ui.studio.cursor_delete', { file: nomCourt })
      : cibleEntree.etat === 'n' ? t('ui.studio.cursor_create', { file: nomCourt })
      : t('ui.studio.cursor_edit', { file: nomCourt });
    majCarteSpatiale(snap.zone || zonePourChemin(chemin), chemin, sid);
    if (!trouver(chemin) && existe) ajouterFichier(chemin, true);
    await ouvrirCheminVivant(chemin, lbl, false, sid);
    if (estAnnule()) return;
    marquer(chemin, existe ? 'ecrit' : 'parti');
    focusPanneau($('#cadre-editeur'), sid);
    const flashCls = !existe ? 'ed-flash-delete'
      : cibleEntree.outil === 'undo_change' ? 'ed-flash-undo'
      : cibleEntree.outil === 'move_path' ? 'ed-flash-move'
      : cibleEntree.etat === 'n' ? 'ed-flash-create' : '';
    if (flashCls) pulseElement($('#cadre-editeur'), flashCls, 900);
    await deplacerCurseurVers($('#ed-titre'), lbl, false, false, sid, 0.35, true, false, 'edit');
    if (estAnnule()) return;
    setCurseurClasse(sid, 'tape', true);
    try {
      await afficherFichierEditeur(cibleEntree, true, { replaySpeed: speed, isCancelled: estAnnule });
    } finally {
      setCurseurClasse(sid, 'tape', false);
    }
    if (estAnnule()) return;
    if (cibleEntree.plus || cibleEntree.moins) {
      setCurseurMode(sid, 'edit', `+${cibleEntree.plus}/-${cibleEntree.moins}`, 'diff');
    }
    return;
  }

  if (snap.type === 'lu') {
    const cibleEntree = snap.entree || null;
    const chemin = snap.chemin || (cibleEntree && cibleEntree.chemin) || '';
    const nomCourt = chemin === '.' ? '.' : chemin.split('/').pop();
    const plageTxt = snap.debut ? `:${snap.debut}${snap.fin ? '-' + snap.fin : '+'}` : '';
    const lblLu = snap.motif
      ? `${snap.outil === 'find_files' ? '🧭' : '🔎'} ${snap.motif.slice(0, 22)}`
      : t('ui.studio.cursor_read', { file: `${nomCourt}${plageTxt}` });
    majCarteSpatiale(snap.zone || zonePourChemin(chemin), chemin, sid);
    setCurseurMode(sid, snap.motif ? 'search' : 'read');
    if (chemin) {
      const noeudLu = await ouvrirCheminVivant(chemin, lblLu, false, sid, !!snap.isDir);
      if (estAnnule()) return;
      if (snap.motif && noeudLu) pulseElement(noeudLu, 'arbre-match-pulse', 950);
      marquer(chemin, 'lu');
    }
    if (cibleEntree) {
      focusPanneau($('#cadre-editeur'), sid);
      const ligneCible = await afficherFichierEditeur(cibleEntree, false, { differeLecture: true, pourLecture: true });
      if (estAnnule()) return;
      await animerLectureEditeur(ligneCible, false, sid, lblLu, { replaySpeed: speed, isCancelled: estAnnule });
    }
    return;
  }

  if (snap.type === 'cmd') {
    await rejouerCmdAnimee(snap, gen);
    return;
  }

  if (snap.type === 'ext') {
    const cible = snap.cible || snap.label || 'mcp';
    majCarteSpatiale('ext', cible, sid);
    if (snap.capture) {
      apercuCapture = {
        name: snap.capture,
        dims: snap.dims || '',
        click: snap.click || null,
        url: snap.url || '',
        label: cible,
        server: snap.server || '',
        tool: snap.tool || ''
      };
      rendreApercuAdaptatif(true);
    }
    const mapNode = $('#studio-map [data-map-zone="ext"]');
    if (mapNode) await deplacerCurseurVers(mapNode, cible.slice(0, 32), true, false, sid, 0.5, true, false, 'nav');
    return;
  }

  if (snap.type === 'web') {
    const cible = snap.url || snap.label || 'web';
    majCarteSpatiale('web', cible, sid);
    const mapNode = $('#studio-map [data-map-zone="web"]');
    if (mapNode) await deplacerCurseurVers(mapNode, cible.slice(0, 32), true, false, sid, 0.5, true, false, 'search');
    return;
  }

  if (snap.type === 'meta') {
    const zone = snap.zone || 'project';
    const cible = snap.cible || snap.label || zone;
    if (zone === 'host') {
      majCarteSpatiale('host', cible, sid);
      const mapNode = $('#studio-map [data-map-zone="host"]');
      if (mapNode) await deplacerCurseurVers(mapNode, cible.slice(0, 32), true, false, sid, 0.5, true, false, 'nav');
    }
  }
}

function effacerFocusTimelineMulti() {
  for (const refs of multiTileEls.values()) {
    if (refs && refs.root) refs.root.classList.remove('multi-tl-focus');
  }
}

function pousserTimelineMulti(st, snap) {
  if (!st || !snap) return;
  if (st.agents.length) return; // each agent's own section tells it
  const entry = Object.assign({
    port: st.port,
    cle: st.cle,
    folder: st.agent ? nomAgentMulti(st.agent) : nomDossier(st.dossier),
    ts: Number(snap.ts) || Date.now(),
  }, snap);
  if (multiTimeline.length > 0 && entry.ts < multiTimeline[multiTimeline.length - 1].ts) {
    let ins = multiTimeline.length;
    while (ins > 0 && multiTimeline[ins - 1].ts > entry.ts) ins -= 1;
    multiTimeline.splice(ins, 0, entry);
    if (!multiLiveFollow && multiTimelineIdx >= ins) multiTimelineIdx += 1;
  } else {
    multiTimeline.push(entry);
  }
  if (multiTimeline.length > MULTI_TIMELINE_MAX) {
    multiTimeline.shift();
    if (multiTimelineIdx > 0) multiTimelineIdx -= 1;
  }
  allegerFrise(multiTimeline, MEM_BUDGET_TEXTE);
  if (multiLiveFollow && !tlReplayActif) {
    multiTimelineIdx = multiTimeline.length - 1;
  }
}

function appliquerEtapeTimelineMulti(snap) {
  if (!snap) return;
  effacerFocusTimelineMulti();
  const st = multiStates.get(snap.cle);
  const refs = multiTileEls.get(snap.cle);
  if (!st || !refs || !refs.root.isConnected) return;
  refs.root.classList.add('multi-tl-focus');
  if (typeof refs.root.scrollIntoView === 'function') {
    refs.root.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'smooth' });
  }
  if (snap.type === 'ecrit' || snap.type === 'lu') {
    const entree = snap.entree || null;
    if (entree) {
      rendreCodeTuileMulti(refs, st, { entreeOverride: entree, pourLecture: snap.type === 'lu' });
    }
  } else if (snap.type === 'cmd') {
    if (refs.cmdWrap) {
      refs.cmdWrap.replaceChildren(
        Object.assign(document.createElement('span'), { className: 'multi-cmd-prompt', textContent: '$' }),
        Object.assign(document.createElement('span'), { className: 'multi-cmd-txt', textContent: snap.commande || snap.label || '' }),
        Object.assign(document.createElement('span'), { className: 'term-badge ' + (snap.ok !== false ? 'ok' : 'ko'), textContent: snap.ok !== false ? 'OK' : 'ERR' })
      );
      refs.footSig = '';
    }
    if (refs.termBody) refs.termBody.scrollTop = refs.termBody.scrollHeight;
    pulseElement(refs.foot, snap.ok !== false ? 'term-ok' : 'term-ko', 660);
  } else if (snap.type === 'ext' && snap.capture && refs.apercuCapWrap && refs.apercuCapImg) {
    refs.apercuCapWrap.hidden = false;
    chargerCapture(refs.apercuCapImg, `./api/scene-capture?name=${encodeURIComponent(snap.capture)}&port=${encodeURIComponent(st.port)}`);
    if (refs.apercuEmpty) refs.apercuEmpty.hidden = true;
    if (refs.apercuFrame) refs.apercuFrame.hidden = true;
  }
}

function revenirDirectMulti() {
  arreterReplay(false);
  multiLiveFollow = true;
  multiTimelineIdx = multiTimeline.length - 1;
  effacerFocusTimelineMulti();
  for (const st of multiStates.values()) {
    st.dirtyCode = true;
    st.dirtyTabs = true;
    st.dirtyTerm = true;
    st.footSig = '';
    majTuileMulti(st, true);
  }
  majBarreTimeline();
}

function allerTimelineMulti(idx, opts = {}) {
  if (!multiTimeline.length) return;
  if (!opts.depuisReplay && tlReplayActif) arreterReplay(false);
  const clamped = Math.max(0, Math.min(multiTimeline.length - 1, idx));
  multiTimelineIdx = clamped;
  const isLast = clamped === multiTimeline.length - 1;
  multiLiveFollow = isLast && !tlReplayActif;
  if (multiLiveFollow && !opts.depuisReplay) {
    effacerFocusTimelineMulti();
    for (const st of multiStates.values()) {
      st.dirtyCode = true;
      st.dirtyTabs = true;
      majTuileMulti(st, true);
    }
    majBarreTimeline();
    return;
  }
  appliquerEtapeTimelineMulti(multiTimeline[clamped]);
  majBarreTimeline();
}

async function rejouerEtapeMultiAnimee(snap, gen) {
  const estAnnule = () => !tlReplayActif || gen !== tlReplayGen || !vueMultiActive;
  if (!snap || estAnnule()) return;
  appliquerEtapeTimelineMulti(snap);
  const st = multiStates.get(snap.cle);
  const refs = multiTileEls.get(snap.cle);
  if (!st || !refs || !refs.root.isConnected || !animerActif()) return;
  const vite = Number(tlReplayVitesse) >= 4;
  if (snap.type === 'ecrit') {
    const entree = snap.entree || null;
    if (entree) {
      const nomCourt = (entree.chemin || '').split('/').pop();
      const lbl = !entree.existe ? t('ui.studio.cursor_delete', { file: nomCourt })
        : entree.etat === 'n' ? t('ui.studio.cursor_create', { file: nomCourt })
        : t('ui.studio.cursor_edit', { file: nomCourt });
      await deplacerCurseurTuile(refs, st, refs.edTitle || refs.code, lbl, { mode: 'edit', vite, ratioX: 0.35 });
      if (estAnnule()) return;
      if (Array.isArray(entree.ops) && entree.ops.length && !vite) {
        await animerCodeTuileMulti(refs, st, entree, false);
      } else {
        rendreCodeTuileMulti(refs, st, { entreeOverride: entree });
      }
      if (!estAnnule() && (entree.plus || entree.moins)) {
        setCurseurTuileMode(refs, 'edit', `+${entree.plus}/-${entree.moins}`, 'diff');
      }
    }
  } else if (snap.type === 'lu') {
    const entree = snap.entree || null;
    const nomCourt = (snap.chemin || snap.label || '').split('/').pop();
    const lbl = t('ui.studio.cursor_read', { file: nomCourt });
    await deplacerCurseurTuile(refs, st, refs.code || refs.direct, lbl, { mode: 'read', vite, ratioX: 0.3 });
    if (!estAnnule() && entree) {
      rendreCodeTuileMulti(refs, st, { entreeOverride: entree, pourLecture: true });
    }
  } else if (snap.type === 'cmd') {
    const target = (refs.termPane && refs.termPane.offsetHeight > 0) ? refs.termBody : refs.foot;
    await deplacerCurseurTuile(refs, st, target, `${t('ui.studio.cursor_cmd')} · ${(snap.commande || '').slice(0, 24)}`, { mode: 'cmd', vite, ratioX: 0.25 });
    if (!estAnnule()) setCurseurTuileMode(refs, 'cmd', snap.ok !== false ? '✓' : '✗', snap.ok !== false ? 'ok' : 'ko');
  }
}

async function boucleReplay(gen, startIdx, onFinish = null, isMulti = false) {
  const list = isMulti ? multiTimeline : historiqueScene;
  for (let i = startIdx; i < list.length; i++) {
    if (!tlReplayActif || gen !== tlReplayGen || vueMultiActive !== isMulti) return;
    if (tlFiltre && pasSuivant(list, i - 1, 1, tlFiltre) !== i) continue;
    const debutEtape = Date.now();
    if (isMulti) {
      multiTimelineIdx = i;
      multiLiveFollow = false;
      majBarreTimeline();
      await rejouerEtapeMultiAnimee(list[i], gen);
    } else {
      timelineIdx = i;
      suivreDirect = false;
      majBoutonSuivre();
      majBarreTimeline();
      await rejouerEtapeAnimee(list[i], gen);
    }
    if (!tlReplayActif || gen !== tlReplayGen || vueMultiActive !== isMulti) return;
    if (i < list.length - 1) {
      const ok = await pauseReplay(320, gen, isMulti);
      if (!ok) return;
      if (!film || film.state !== 'paused') dureeEtapeMs += ((Date.now() - debutEtape) * tlReplayVitesse - dureeEtapeMs) * 0.2;
    }
  }
  if (gen === tlReplayGen && tlReplayActif && vueMultiActive === isMulti) {
    tlReplayActif = false;
    if (isMulti) {
      multiTimelineIdx = multiTimeline.length - 1;
      multiLiveFollow = true;
      effacerFocusTimelineMulti();
      for (const st of multiStates.values()) {
        st.dirtyCode = true;
        majTuileMulti(st, true);
      }
    } else {
      timelineIdx = historiqueScene.length - 1;
      suivreDirect = !archiveMode;
      majBoutonSuivre();
    }
    majBarreTimeline();
    if (typeof onFinish === 'function') {
      await onFinish();
    }
  }
}

function demarrerReplay(opts = {}) {
  const isMulti = vueMultiActive;
  const list = isMulti ? multiTimeline : historiqueScene;
  if (list.length < 2) return;
  const curIdx = isMulti ? multiTimelineIdx : timelineIdx;
  const startIdx = Number.isInteger(opts.startIdx)
    ? Math.max(0, Math.min(list.length - 1, opts.startIdx))
    : ((curIdx < 0 || curIdx >= list.length - 1) ? 0 : curIdx);
  tlReplayGen += 1;
  const gen = tlReplayGen;
  tlReplayActif = true;
  if (isMulti) {
    multiTimelineIdx = startIdx;
    multiLiveFollow = false;
  } else {
    timelineIdx = startIdx;
    suivreDirect = false;
    majBoutonSuivre();
  }
  majBarreTimeline();
  boucleReplay(gen, startIdx, opts.onFinish || null, isMulti).catch(() => {
    if (gen === tlReplayGen) arreterReplay(true);
  });
}

function pousserTimeline(snap) {
  if (snap.entree) {
    // Own copy: the live file cache trims and reuses its entries.
    snap.entree = Object.assign({}, snap.entree);
    if (snap.entree.changeId) snap.changeId = snap.entree.changeId;
  }
  historiqueScene.push(snap);
  const maxSteps = archiveMode ? 500 : TIMELINE_MAX;
  if (historiqueScene.length > maxSteps) {
    historiqueScene.shift();
    if (timelineIdx > 0) timelineIdx -= 1;
  }
  // Step contents are kept within a memory budget (no limit in archive mode)
  allegerFrise(historiqueScene, archiveMode ? Infinity : MEM_BUDGET_TEXTE);
  if (suivreDirect && !tlReplayActif && !archiveMode) {
    timelineIdx = historiqueScene.length - 1;
  }
  majBarreTimeline();
}
function allerTimeline(idx, opts = {}) {
  if (vueMultiActive) {
    allerTimelineMulti(idx, opts);
    return;
  }
  if (!historiqueScene.length) return;
  if (!opts.depuisReplay && tlReplayActif) arreterReplay(false);
  const clamped = Math.max(0, Math.min(historiqueScene.length - 1, idx));
  timelineIdx = clamped;
  const snap = historiqueScene[clamped];
  const isLast = clamped === historiqueScene.length - 1;
  suivreDirect = !archiveMode && isLast && !tlReplayActif;
  majBoutonSuivre();
  majBarreTimeline();
  const cibleEntree = snap.entree || null;
  if (cibleEntree) afficherFichierEditeur(cibleEntree, false);
  else if (snap.type === 'cmd' && !voirTerminal) $('#toggle-terminal').click();
}
if ($('#tl-play')) $('#tl-play').addEventListener('click', () => {
  if (tlReplayActif) arreterReplay(true);
  else demarrerReplay();
});
if ($('#tl-speed')) $('#tl-speed').addEventListener('change', ev => {
  tlReplayVitesse = Number(ev.target.value) || 1;
});
if ($('#tl-range')) $('#tl-range').addEventListener('input', ev => allerTimeline(Number(ev.target.value)));
function allerPasFiltre(sens) {
  const list = vueMultiActive ? multiTimeline : historiqueScene;
  const cur = vueMultiActive ? multiTimelineIdx : timelineIdx;
  const i = pasSuivant(list, cur < 0 ? list.length - 1 : cur, sens, tlFiltre);
  if (i >= 0) allerTimeline(i);
}
if ($('#tl-prev')) $('#tl-prev').addEventListener('click', () => allerPasFiltre(-1));
if ($('#tl-next')) $('#tl-next').addEventListener('click', () => allerPasFiltre(1));
if ($('#tl-filtre')) $('#tl-filtre').addEventListener('change', ev => {
  tlFiltre = ev.target.value;
  majBarreTimeline();
});
// Active changes made at or after the first write from step `idx` on.
function changementsDepuisPas(idx) {
  const pas = historiqueScene.slice(Math.max(0, idx)).find(p => p.changeId);
  if (!pas) return [];
  const dernier = historiqueScene.reduce((m, p) => Math.max(m, p.changeId || 0), 0);
  return annulablesDepuis((dernierMcp && dernierMcp.changements) || [], pas.changeId, dernier);
}
function majBoutonRewind() {
  const btn = $('#tl-rewind');
  if (!btn) return;
  btn.hidden = !($('#studio-timeline')?.dataset.mode === 'replay' && !vueMultiActive && changementsDepuisPas(timelineIdx).length);
}
if ($('#tl-rewind')) $('#tl-rewind').addEventListener('click', async () => {
  // The list may be a poll behind: read it again before choosing what to undo.
  const encore = vueGardee();
  const frais = await fetchMcpLatest().catch(() => null);
  if (!encore()) return;
  if (frais) afficherMcp(frais);
  const ids = changementsDepuisPas(timelineIdx);
  if (!ids.length) return;
  const btn = $('#tl-rewind');
  confirmerAction(t('ui.studio.tl_rewind_confirm', { count: ids.length }), () => avecChargement(btn, async () => {
    arreterReplay(false);
    let faits = 0;
    // Newest first; stop at the first refusal so nothing older is undone on top of it.
    for (const id of ids) {
      const r = await api('mcp-annuler', { id, port: instancePort }).catch(e => ({ ok: false, message: e.message }));
      if (!r.ok) { toast(r.message, true); break; }
      faits++;
    }
    if (faits === ids.length) toast(t('ui.studio.tl_rewind_done', { count: faits }));
    await Promise.all([sonder(), sonderScene()]);
    if (historiqueScene.length) allerTimeline(historiqueScene.length - 1);
  }));
});
if ($('#tl-live')) $('#tl-live').addEventListener('click', () => {
  if (vueMultiActive) {
    revenirDirectMulti();
    return;
  }
  if (archiveMode) {
    quitterModeArchive();
    return;
  }
  arreterReplay(false);
  if (historiqueScene.length) allerTimeline(historiqueScene.length - 1);
  else majBarreTimeline();
});

// ---- Saved Sessions & Archive Mode + Synchronized Replay Recording ----
function rendreListeSessionsArchive() {
  const cont = $('#sessions-archive-list');
  if (!cont) return;
  if (!savedSessionsList.length) {
    cont.replaceChildren(Object.assign(document.createElement('p'), {
      className: sessionsSauveesErreur ? 'erreur-champ' : 'doux',
      textContent: sessionsSauveesErreur || t('ui.studio.sessions_empty'),
    }));
    return;
  }
  cont.replaceChildren(...savedSessionsList.map(sess => {
    const isLoaded = !!(archiveMode && archiveMode.id === sess.id);
    const item = Object.assign(document.createElement('div'), {
      className: 'session-arch-item' + (isLoaded ? ' active' : ''),
    });
    const top = Object.assign(document.createElement('div'), { className: 'session-arch-top' });
    top.append(Object.assign(document.createElement('span'), {
      className: 'session-arch-title',
      textContent: `${sess.pinned ? '📌 ' : ''}${sess.title || sess.id}`,
      title: sess.title || sess.id,
    }));
    if (sess.auto) {
      top.append(Object.assign(document.createElement('span'), {
        className: 'rec-tag',
        textContent: t('ui.studio.sessions_auto'),
      }));
    }
    const meta = Object.assign(document.createElement('div'), { className: 'session-arch-meta' });
    const dt = sess.endedAt ? new Date(sess.endedAt).toLocaleString([], { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' }) : '';
    meta.textContent = [t('ui.studio.sessions_steps', { count: sess.eventCount || 0 }), dt].filter(Boolean).join(' · ');

    const acts = Object.assign(document.createElement('div'), { className: 'session-arch-actions' });
    const bLoad = Object.assign(document.createElement('button'), {
      type: 'button',
      className: 'mini-btn principal',
      textContent: t('ui.studio.sessions_load'),
    });
    bLoad.addEventListener('click', () => chargerSessionArchive(sess.id));
    acts.append(bLoad);

    const bExp = Object.assign(document.createElement('button'), {
      type: 'button',
      className: 'mini-btn',
      textContent: t('ui.studio.sessions_export'),
    });
    bExp.addEventListener('click', () => exporterSessionArchive(sess.id, sess.title));
    acts.append(bExp);

    const bPin = Object.assign(document.createElement('button'), {
      type: 'button',
      className: 'mini-btn',
      textContent: sess.pinned ? t('ui.studio.rec_unpin') : t('ui.studio.rec_pin'),
    });
    bPin.addEventListener('click', () => actionSessionArchive(sess.pinned ? 'unpin' : 'pin', sess.id));
    acts.append(bPin);

    const bDel = Object.assign(document.createElement('button'), {
      type: 'button',
      className: 'mini-btn danger',
      textContent: t('ui.studio.modal_discard'),
    });
    bDel.addEventListener('click', () => {
      confirmerAction(t('ui.studio.sessions_delete_confirm', { title: sess.title || sess.id }), () => actionSessionArchive('delete', sess.id));
    });
    acts.append(bDel);

    item.append(top, meta, acts);
    return item;
  }));
}

async function chargerListeSessionsArchive() {
  const encore = vueGardee();
  const r = await api('sessions-saved' + mcpQuery('')).catch(e => ({ ok: false, error: e.message }));
  if (!encore()) return;
  savedSessionsList = (r && r.ok && Array.isArray(r.sessions)) ? r.sessions : [];
  sessionsSauveesErreur = r && r.ok ? '' : ((r && (r.error || r.erreur)) || t('ui.err.request_failed'));
  rendreListeSessionsArchive();
}

async function sauvegarderSessionCourante(title = '') {
  try {
    const r = await api('sessions-save', { port: instancePort, title: String(title || '').trim() });
    if (!r || !r.ok) {
      toast((r && r.error) || t('ui.err.request_failed'), true);
      return;
    }
    toast(t('ui.studio.sessions_saved_ok', { title: (r.session && r.session.title) || title || 'Session' }));
    if ($('#sessions-save-title')) $('#sessions-save-title').value = '';
    await chargerListeSessionsArchive();
  } catch (e) {
    toast(e.message, true);
  }
}

async function actionSessionArchive(action, id, extra = {}) {
  try {
    const r = await api('sessions-saved-action', { port: instancePort, action, id, ...extra });
    if (!r || !r.ok) {
      toast((r && r.error) || t('ui.err.request_failed'), true);
      return;
    }
    if (action === 'delete') {
      if (archiveMode && archiveMode.id === id) quitterModeArchive();
      toast(t('ui.studio.sessions_deleted'));
    }
    await chargerListeSessionsArchive();
  } catch (e) {
    toast(e.message, true);
  }
}

async function exporterSessionArchive(id, title = '') {
  try {
    const r = await api('sessions-saved' + mcpQuery(`id=${encodeURIComponent(id)}&pre=0`));
    if (!r || !r.ok || !r.archive) {
      toast((r && r.error) || t('ui.err.request_failed'), true);
      return;
    }
    const blob = new Blob([JSON.stringify(r.archive, null, 2)], { type: 'application/json' });
    const safe = String(title || id).replace(/[^a-zA-Z0-9_-]+/g, '-').replace(/^-+|-+$/g, '') || id;
    const a = Object.assign(document.createElement('a'), {
      href: URL.createObjectURL(blob),
      download: `${safe}.rebound-session.json`,
    });
    document.body.append(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(a.href), 30000);
  } catch (e) {
    toast(e.message, true);
  }
}

async function importerSessionArchiveFichier(file) {
  if (!file) return;
  try {
    const txt = await file.text();
    const parsed = JSON.parse(txt);
    const r = await api('sessions-save', { port: instancePort, import: parsed });
    if (!r || !r.ok) {
      toast((r && r.error) || t('ui.err.request_failed'), true);
      return;
    }
    toast(t('ui.studio.sessions_imported_ok', { title: (r.session && r.session.title) || file.name }));
    await chargerListeSessionsArchive();
  } catch (e) {
    toast(e.message, true);
  }
}

function viderAffichagePourArchive() {
  vueGen++;
  arreterReplay(false);
  fichiersTouches.clear();
  ordreOngletsEd.length = 0;
  fichierAffiche = null;
  historiqueScene.length = 0;
  timelineIdx = -1;
  $('#ed-onglets').replaceChildren();
  $('#ed-code').replaceChildren();
  $('#ed-vide').hidden = false;
  $('#fil-liste').replaceChildren();
  nbFil = 0; $('#fil-compte').textContent = '0';
  nbTours = 0; dernierTourTs = 0; tourCourantEl = null; tourCourantCount = 0;
  dernierFilSig = ''; dernierFilTs = 0; dernierFilEl = null; dernierFilCount = 1;
  $('#terminal').replaceChildren();
  nbCmds = 0; $('#term-compte').textContent = '';
}

async function chargerSessionArchive(id) {
  const encore = vueGardee();
  try {
    const r = await api('sessions-saved' + mcpQuery(`id=${encodeURIComponent(id)}&pre=1`));
    if (!encore()) return;
    if (!r || !r.ok || !r.archive) {
      toast((r && r.error) || t('ui.err.request_failed'), true);
      return;
    }
    const arch = r.archive;
    const liveBackup = archiveMode ? archiveMode.liveBackup : {
      historiqueScene: historiqueScene.slice(),
      timelineIdx,
      fichiersTouches: new Map(fichiersTouches),
      ordreOngletsEd: ordreOngletsEd.slice(),
      fichierAffiche,
      nbCmds,
      nbFil,
      nbTours,
      termNodes: [...$('#terminal').childNodes],   // the nodes themselves: a clone loses its click handlers
      filNodes: [...$('#fil-liste').childNodes],
      bufferedEvents: attente.splice(0),
    };
    archiveMode = {
      id: arch.id,
      title: arch.title || arch.id,
      createdAt: arch.createdAt || '',
      endedAt: arch.endedAt || '',
      liveBackup,
    };
    viderAffichagePourArchive();
    suivreDirect = false;
    hydraterScene(Array.isArray(arch.events) ? arch.events : [], { archive: true });
    if (historiqueScene.length) allerTimeline(0);
    else majBarreTimeline();
    fermerTousMenus();
    rendreListeSessionsArchive();
    toast(t('ui.studio.archive_loaded', { title: archiveMode.title }));
  } catch (e) {
    toast(e.message, true);
  }
}

function quitterModeArchive() {
  if (!archiveMode) return;
  arreterReplay(false);
  const backup = archiveMode.liveBackup;
  archiveMode = null;
  const buffered = (backup && Array.isArray(backup.bufferedEvents)) ? backup.bufferedEvents.slice() : [];
  fichiersTouches.clear();
  if (backup && backup.fichiersTouches) {
    for (const [k, v] of backup.fichiersTouches.entries()) fichiersTouches.set(k, v);
  }
  ordreOngletsEd.length = 0;
  if (backup && backup.ordreOngletsEd) ordreOngletsEd.push(...backup.ordreOngletsEd);
  historiqueScene.length = 0;
  if (backup && backup.historiqueScene) historiqueScene.push(...backup.historiqueScene);
  timelineIdx = (backup && typeof backup.timelineIdx === 'number') ? backup.timelineIdx : historiqueScene.length - 1;
  nbCmds = (backup && backup.nbCmds) || 0;
  nbFil = (backup && backup.nbFil) || 0;
  nbTours = (backup && backup.nbTours) || 0;
  $('#fil-compte').textContent = String(nbFil);
  $('#term-compte').textContent = nbCmds ? t('ui.studio.cmd_count', { count: nbCmds }) : '';
  $('#stat-cmds').textContent = String(nbCmds);
  $('#terminal').replaceChildren(...((backup && backup.termNodes) || []));
  $('#fil-liste').replaceChildren(...((backup && backup.filNodes) || []));
  tourCourantEl = $('#fil-liste .fil-tour') || null;
  suivreDirect = true;
  if (backup && backup.fichierAffiche) {
    afficherFichierEditeur(backup.fichierAffiche, false);
  } else if (ordreOngletsEd.length && fichiersTouches.has(ordreOngletsEd[0])) {
    afficherFichierEditeur(fichiersTouches.get(ordreOngletsEd[0]), false);
  } else {
    $('#ed-onglets').replaceChildren();
    $('#ed-code').replaceChildren();
    $('#ed-vide').hidden = false;
  }
  majListeChangements();
  $('#stat-modifies').textContent = String([...fichiersTouches.values()].filter(f => f.etat !== 'r').length);
  if (buffered.length) {
    if (backup.perdus) signalerPerte(backup.perdus);
    hydraterScene(buffered, { tout: true });
  }
  majBoutonSuivre();
  majBarreTimeline();
  rendreListeSessionsArchive();
  toast(t('ui.studio.archive_restored', { count: buffered.length }));
}

$('#btn-sessions-archive')?.addEventListener('click', ev => {
  ev.stopPropagation();
  const pop = $('#sessions-archive-pop');
  if (!pop) return;
  const ouvert = !pop.hidden;
  fermerTousMenus('sessions-archive');
  pop.hidden = ouvert;
  $('#btn-sessions-archive').setAttribute('aria-expanded', String(!ouvert));
  if (!ouvert) chargerListeSessionsArchive();
});
$('#sessions-archive-fermer')?.addEventListener('click', () => {
  if ($('#sessions-archive-pop')) $('#sessions-archive-pop').hidden = true;
  $('#btn-sessions-archive')?.setAttribute('aria-expanded', 'false');
});
$('#sessions-save-form')?.addEventListener('submit', ev => {
  ev.preventDefault();
  sauvegarderSessionCourante($('#sessions-save-title')?.value || '');
});
$('#sessions-import-btn')?.addEventListener('click', () => $('#sessions-import-input')?.click());
$('#sessions-import-input')?.addEventListener('change', ev => {
  const f = ev.target.files && ev.target.files[0];
  ev.target.value = '';
  if (f) importerSessionArchiveFichier(f);
});

// ---- "Record" menu: live, or the replay (same steps as the auto-replay, filter included) ----
function dureeEnMots(ms) {
  const s = Math.max(5, Math.round(ms / 5000) * 5);
  const min = Math.floor(s / 60), reste = s % 60;
  return [min ? `${min} min` : '', reste ? `${reste} s` : ''].filter(Boolean).join(' ');
}
function etapesReplay(list, debut) {
  let n = 0;
  for (let i = debut; i < list.length; i++) if (!tlFiltre || pasSuivant(list, i - 1, 1, tlFiltre) === i) n += 1;
  return n;
}
function choixReplay() {
  const list = vueMultiActive ? multiTimeline : historiqueScene;
  const brut = vueMultiActive ? multiTimelineIdx : timelineIdx;
  const cur = Math.max(0, Math.min(list.length - 1, brut < 0 ? list.length - 1 : brut));
  const depuisCourante = document.querySelector('input[name="replay-rec-range"]:checked')?.value === 'current';
  const vitesse = Number($('#replay-rec-speed')?.value) || 1;
  const debut = depuisCourante && cur < list.length - 1 ? cur : 0;
  return { list, cur, debut, vitesse, etapes: etapesReplay(list, debut) };
}
function majMenuFilm() {
  const radio = document.querySelector('input[name="replay-rec-range"][value="current"]');
  const { list, cur } = choixReplay();
  const total = list.length;
  const aDebut = total >= 2 && cur < total - 1;
  if (radio) {
    radio.disabled = !aDebut;
    if (!aDebut && radio.checked) document.querySelector('input[name="replay-rec-range"][value="start"]').checked = true;
  }
  const { etapes, vitesse } = choixReplay();
  $('#replay-rec-cur-lbl').textContent = aDebut
    ? t('ui.studio.rec_replay_from_current', { cur: cur + 1, total })
    : t('ui.studio.film_from_current_hint');
  $('#film-replay-opts').hidden = total < 2;
  $('#filmer-replay-go').disabled = total < 2 || etapes === 0;
  $('#film-replay-info').textContent = total < 2
    ? t('ui.studio.rec_replay_need_steps')
    : (etapes === 0
      ? t('ui.studio.film_replay_filtered')
      : t('ui.studio.film_replay_info', { count: etapes, time: dureeEnMots(etapes * dureeEtapeMs / vitesse) }));
}
function fermerMenuFilm() {
  const pop = $('#film-pop');
  if (!pop || pop.hidden) return;
  pop.hidden = true;
  $('#filmer')?.setAttribute('aria-expanded', 'false');
}
$('#filmer')?.addEventListener('click', ev => {
  ev.stopPropagation();
  const pop = $('#film-pop');
  if (!pop) return;
  if (!pop.hidden) { fermerMenuFilm(); return; }
  fermerTousMenus('film');
  $('#replay-rec-speed').value = String(tlReplayVitesse);
  pop.hidden = false;
  $('#filmer').setAttribute('aria-expanded', 'true');
  majMenuFilm();
  positionnerPopover(pop);
});
$('#film-pop')?.addEventListener('change', majMenuFilm);
$('#film-pop-fermer')?.addEventListener('click', () => { fermerMenuFilm(); $('#filmer')?.focus(); });
$('#filmer-direct')?.addEventListener('click', () => { fermerMenuFilm(); filmer({ mode: 'live' }); });
$('#filmer-replay-go')?.addEventListener('click', () => {
  const { debut, vitesse } = choixReplay();
  fermerMenuFilm();
  filmer({ mode: 'replay', startIdx: debut, speed: vitesse });
});

majBarreTimeline();

function construireEntreeEcrit(e) {
  let ops = Array.isArray(e.ops) ? e.ops : null;
  let plus = typeof e.plus === 'number' ? e.plus : 0;
  let moins = typeof e.moins === 'number' ? e.moins : 0;
  if (!ops && (e.avant !== null || e.apres !== null)) {
    const diff = diffLignes(e.avant ?? '', e.apres ?? '');
    plus = diff.filter(o => o.type === '+').length;
    moins = diff.filter(o => o.type === '-').length;
    ops = fenetre(diff, CONTEXTE);
  }
  const estNeuf = typeof e.estNeuf === 'boolean' ? e.estNeuf : e.avant === null;
  return {
    chemin: e.chemin, outil: e.outil,
    avant: ops ? null : (e.avant ?? null),
    apres: e.apres ?? null,
    ops,
    lignesHtml: null,
    existe: e.existe, erreur: e.erreur,
    changeId: e.changeId || 0, sessionId: e.sessionId || '',
    plus, moins,
    _intraDone: Boolean(e.intra),
    etat: !e.existe ? 'd' : estNeuf ? 'n' : 'm',
  };
}
async function jouerEcrit(e, vite) {
  const encore = vueGardee();
  const entree = construireEntreeEcrit(e);
  fichiersTouches.delete(e.chemin);
  fichiersTouches.set(e.chemin, entree);
  elaguerMemoireFichiers();
  const existingDraft = ideDrafts.get(e.chemin);
  if (existingDraft && !/^studio_/.test(e.outil || '')) {
    rechargerBrouillon(e.chemin, existingDraft);
  }
  $('#stat-modifies').textContent = String([...fichiersTouches.values()].filter(f => f.etat !== 'r').length);
  majListeChangements();
  pousserTimeline({ type: 'ecrit', label: e.chemin.split('/').pop(), chemin: e.chemin, entree, sessionId: e.sessionId || '', outil: e.outil || '', zone: e.zone || zonePourChemin(e.chemin), existe: e.existe !== false });
  if (apercuBase && /\.(html?|css|js|svg|json)$/i.test(e.chemin)) {
    const cibleHtml = /\.html?$/i.test(e.chemin) && e.existe ? e.chemin : apercuPage;
    if (cibleHtml) chargerApercu(apercuBase, cibleHtml, true);
  }
  ajouterOnglet(e.chemin);
  const sessBadge = e.sessionId ? badgeSessionHtml(e.sessionId) : '';
  const metaDiff = sessBadge + ((entree.plus || entree.moins) ? `<span class="diff-plus">+${entree.plus}</span><span class="diff-moins">−${entree.moins}</span><span>${echappeHtml(e.outil || '')}</span>` : `<span>${echappeHtml(e.outil || '')}</span>`);
  const cheminFil = e.chemin;
  ajouterFil(e.existe ? (entree.etat === 'n' ? '✨' : '✏️') : '🗑️', cheminFil, metaDiff, () => ouvrirFichierParChemin(cheminFil));
  const nomCourt = e.chemin.split('/').pop();
  const lbl = !e.existe ? t('ui.studio.cursor_delete', { file: nomCourt })
    : entree.etat === 'n' ? t('ui.studio.cursor_create', { file: nomCourt })
    : t('ui.studio.cursor_edit', { file: nomCourt });
  if (!trouver(e.chemin) && e.existe) ajouterFichier(e.chemin, true);
  await ouvrirCheminVivant(e.chemin, lbl, vite || attente.length >= RATTRAPAGE, e.sessionId || '');
  if (!encore()) return;
  marquer(e.chemin, e.existe ? 'ecrit' : 'parti');
  if (e.avant === null && e.apres === null && !e.ops && e.existe) rafraichirArbre = true;
  if (seulementModifies) filtrerArbre();
  if (suivreDirect) {
    focusPanneau($('#cadre-editeur'), e.sessionId || '');
    if (animerPeut(vite)) {
      const flashCls = !e.existe ? 'ed-flash-delete'
        : e.outil === 'undo_change' ? 'ed-flash-undo'
        : e.outil === 'move_path' ? 'ed-flash-move'
        : entree.etat === 'n' ? 'ed-flash-create' : '';
      if (flashCls) pulseElement($('#cadre-editeur'), flashCls, 900);
    }
    await deplacerCurseurVers($('#ed-titre'), lbl, false, vite, e.sessionId || '', 0.35, true, false, 'edit');
    if (!encore()) return;
    setCurseurClasse(e.sessionId || '', 'tape', true);
    await afficherFichierEditeur(entree, !vite);
    setCurseurClasse(e.sessionId || '', 'tape', false);
    if (entree.plus || entree.moins) {
      setCurseurMode(e.sessionId || '', 'edit', `+${entree.plus}/-${entree.moins}`, 'diff');
    }
  } else majOngletsEditeur();
}
let reperesEls = [];
$('#reperes').addEventListener('click', ev => {
  const m = ev.target && ev.target.closest('i[data-idx]');
  if (!m) return;
  const el = reperesEls[Number(m.dataset.idx)];
  if (el && el.isConnected) centrer($('#editeur'), el, true);
});
function poserReperes(types, els) {
  reperesEls = els;
  const liste = reperes(types);
  const step = liste.length > 120 ? Math.ceil(liste.length / 120) : 1;
  const frag = document.createDocumentFragment();
  for (let k = 0; k < liste.length; k += step) {
    const r = liste[k];
    const i = Math.round(r.pos * types.length);
    const m = document.createElement('i');
    m.className = r.t === '+' ? 'plus' : 'moins';
    m.style.top = (r.pos * 100) + '%';
    m.dataset.idx = String(i);
    frag.append(m);
  }
  $('#reperes').replaceChildren(frag);
}

async function jouerCmd(e, vite) {
  if (e && e.jobId && ideRenderedJobIds.has(e.jobId)) return;
  const term = $('#terminal');
  nbCmds++;
  $('#term-compte').textContent = t('ui.studio.cmd_count', { count: nbCmds });
  $('#stat-cmds').textContent = String(nbCmds);
  $('#term-dot').className = 'term-dot ' + (e.ok ? 'ok' : 'ko');
  const youBadge = e && e.source === 'human' ? `<span class="term-you-badge">${echappeHtml(t('ui.studio.ide_you_badge'))}</span>` : '';
  ajouterFil('⌨️', e.commande, `${youBadge}${e.sessionId ? badgeSessionHtml(e.sessionId) : ''}<span class="term-badge ${e.ok ? 'ok' : 'ko'}">${e.ok ? 'OK' : 'ERR'}</span>`, () => {
    if (!voirTerminal) $('#toggle-terminal').click();
    $('#terminal').scrollTop = $('#terminal').scrollHeight;
  });
  // Reuse any live in-progress command block in place so there is zero layout jump or duplicate block
  const liveBlocs = [...term.querySelectorAll('.term-bloc.en-cours')];
  const blocExistant = liveBlocs.find(b => b.dataset.cmdText && e.commande.startsWith(b.dataset.cmdText)) || liveBlocs[0] || null;
  const bloc = blocExistant || Object.assign(document.createElement('div'), { className: 'term-bloc' });
  bloc.classList.remove('en-cours');
  bloc.dataset.ok = e.ok ? '1' : '0';
  delete bloc.dataset.liveCmdKey;
  delete bloc.dataset.cmdText;
  delete bloc.dataset.finishing;
  const entete = Object.assign(document.createElement('div'), { className: 'term-entete' });
  const invite = Object.assign(document.createElement('span'), { className: 'invite' + (e.ok ? '' : ' rate') });
  const heure = Object.assign(document.createElement('span'), { className: 'term-heure', textContent: new Date().toLocaleTimeString().slice(0, 8) });
  const badge = Object.assign(document.createElement('span'), { className: 'term-badge ' + (e.ok ? 'ok' : 'ko'), textContent: e.ok ? 'OK' : 'ERR' });
  const corps = Object.assign(document.createElement('div'), { className: 'term-sortie' });
  if (e && e.source === 'human') {
    entete.append(Object.assign(document.createElement('span'), { className: 'term-you-badge', textContent: t('ui.studio.ide_you_badge') }));
  } else if (e.sessionId && sessionMetaMap.size >= 2) { const s = infoSession(e.sessionId); const sp = Object.assign(document.createElement('span'), { className: 'sess-tag', textContent: badgeSessionCourt(s), title: s.label }); sp.style.setProperty('--sess-c', s.couleur); entete.append(sp); }
  entete.append(invite, heure, badge);
  bloc.replaceChildren(entete, corps);
  if (!blocExistant) {
    term.append(bloc);
    if (!vite && vitesseStudio !== 0) pulseElement(bloc, 'term-entree', 250);
  }
  while (term.childElementCount > TERMINAL_MAX) term.firstChild.remove();
  term.scrollTop = term.scrollHeight;
  if (voirTerminal) {
    focusPanneau($('#pane-terminal'), e.sessionId || '');
    await deplacerCurseurVers(bloc, `${t('ui.studio.cursor_cmd')} · ${e.commande.slice(0, 28)}`, false, vite, e.sessionId || '', 0.25, true, false, 'cmd');
    setCurseurClasse(e.sessionId || '', 'tape', true);
  }
  const cmd = '$ ' + e.commande;
  if (vite || vitesseStudio === 0 || attente.length > 0) invite.textContent = cmd;
  else {
    invite.classList.add('en-saisie');
    for (let i = 1; i <= cmd.length; i += Math.max(2, Math.ceil(cmd.length / 18))) { invite.textContent = cmd.slice(0, i); await pause(vit(9, 5)); }
    invite.classList.remove('en-saisie');
  }
  invite.textContent = cmd;
  const sortie = e.sortie.replace(/\s+$/, '').split('\n');
  if (vite || vitesseStudio === 0 || attente.length >= RATTRAPAGE || sortie.length > 35) {
    const frag = document.createDocumentFragment();
    for (const l of sortie) frag.append(Object.assign(document.createElement('div'), { textContent: l }));
    corps.append(frag);
    term.scrollTop = term.scrollHeight;
  } else {
    const delai = Math.min(vit(16, 8), 260 / Math.max(1, sortie.length));
    for (const l of sortie) {
      corps.append(Object.assign(document.createElement('div'), { className: 'neuf', textContent: l }));
      if (attente.length === 0) {
        term.scrollTop = term.scrollHeight;
        await pause(delai);
      }
    }
    term.scrollTop = term.scrollHeight;
  }
  if (!vite && vitesseStudio !== 0) pulseElement(bloc, e.ok ? 'term-ok' : 'term-ko', 660);
  filtrerTerminal();
  if (e.devUrl) {
    apercuDevUrl = e.devUrl;
    rendreApercuAdaptatif(true);
  }
  if (voirTerminal) setCurseurMode(e.sessionId || '', 'cmd', e.ok ? '✓' : '✗', e.ok ? 'ok' : 'ko');
}
async function animerLectureEditeur(ligneDebut, vite, sessionId, lbl, opts = {}) {
  const replaySpeed = Number(opts && opts.replaySpeed) > 0 ? Number(opts.replaySpeed) : 0;
  const isCancelled = typeof (opts && opts.isCancelled) === 'function' ? opts.isCancelled : null;
  const code = $('#ed-code');
  const scrollBox = $('#editeur');
  if (!code || !scrollBox || vite || !ANIME || (vitesseStudio === 0 && !replaySpeed) || (!replaySpeed && attente.length >= RATTRAPAGE) || vueMultiActive) {
    revelerLignesALire(code);
    await deplacerCurseurVers(ligneDebut || $('#ed-titre'), lbl, false, vite, sessionId, 0.25, true, false, 'read');
    return;
  }
  const aLire = [...code.querySelectorAll('.l[data-a-lire="1"]')];
  const lues = aLire.length ? aLire : [...code.querySelectorAll('.l.ligne-lue')];
  const allL = [...code.querySelectorAll('.l')];
  let cibleLines;
  if (lues.length) {
    cibleLines = lues.slice(0, 160);
  } else if (allL.length) {
    const startIdx = ligneDebut ? Math.max(0, allL.indexOf(ligneDebut)) : 0;
    cibleLines = allL.slice(startIdx, startIdx + 120);
  } else {
    cibleLines = [];
  }
  if (!cibleLines.length) {
    revelerLignesALire(code);
    await deplacerCurseurVers($('#ed-titre'), lbl, false, vite, sessionId, 0.25, true, false, 'read');
    return;
  }
  const first = cibleLines[0];
  if (cibleLines.length === 1) {
    await deplacerCurseurVers(first, lbl, false, false, sessionId, 0.24, true, false, 'read');
    if (first.dataset.aLire === '1') { delete first.dataset.aLire; first.classList.add('ligne-lue'); }
    first.classList.add('ligne-scan-lu');
    await pause(vit(85, 45));
    first.classList.remove('ligne-scan-lu');
    revelerLignesALire(code);
    return;
  }
  await deplacerCurseurVers(first, lbl, false, false, sessionId, 0.22, true, false, 'read');
  if (attente.length >= RATTRAPAGE || !first.isConnected) {
    revelerLignesALire(code);
    return;
  }
  const qFactor = replaySpeed ? 1 : (attente.length >= 4 ? 0.35 : attente.length >= 2 ? 0.65 : 1);
  const speedMult = replaySpeed ? Math.max(0.18, Math.min(2, 1 / replaySpeed)) : vit(1, 0.52);
  await animerDefilementLecture(scrollBox, code, cibleLines, {
    speedMult,
    qFactor,
    revealRead: aLire.length > 0,
    isCancelled: () => (!replaySpeed && attente.length >= RATTRAPAGE) || vueMultiActive || ongletActuel !== 'studio' || Boolean(isCancelled && isCancelled()),
    onLine: lineEl => {
      deplacerCurseurVers(lineEl, lbl, false, true, sessionId, 0.22, true, false, 'read');
    }
  });
}
function peuplerEntreesArbre(entrees) {
  if (!racine || !Array.isArray(entrees) || !entrees.length) return;
  for (const raw of entrees.slice(0, 24)) {
    const isDir = raw.endsWith('/');
    const clean = raw.replace(/\/+$/, '');
    if (!clean || clean === '.' || trouver(clean)) continue;
    ajouterFichier(clean, false, false, isDir);
  }
}
function creerOuMajEntreeLu(e) {
  let entreeLu = fichiersTouches.get(e.chemin);
  const neuve = entreeLu ? null : entreeLecture(e);
  if (neuve) {
    entreeLu = neuve;
    fichiersTouches.delete(e.chemin);
    fichiersTouches.set(e.chemin, entreeLu);
    elaguerMemoireFichiers();
    ajouterOnglet(e.chemin);
  } else if (entreeLu) majEntreeLecture(entreeLu, e);
  return entreeLu;
}
async function animerEventailLectures(lot, vite) {
  const encore = vueGardee();
  const sid = lot[0].sessionId || '';
  const fanNodes = [];
  let dernierEntree = null, dernierEvt = null;
  for (const e of lot) {
    const zone = e.zone || zonePourChemin(e.chemin);
    majCarteSpatiale(zone, e.chemin, e.sessionId || '');
    if (Array.isArray(e.entrees)) peuplerEntreesArbre(e.entrees);
    const entreeLu = creerOuMajEntreeLu(e);
    const estDir = !!e.isDir || e.outil === 'list_directory';
    let n = trouver(e.chemin);
    if (!n && (zone !== 'project' || estDir)) n = ajouterFichier(e.chemin, true, false, estDir);
    if (n) {
      for (let p = n.el.parentElement; p && p !== racine.el; p = p.parentElement) {
        if (p.tagName === 'DETAILS') p.open = true;
      }
      const el = n.enfants ? n.el.firstChild : n.el;
      if (el) fanNodes.push(el);
    }
    marquer(e.chemin, 'lu', false);
    const plageTxt = e.debut ? `:${e.debut}${e.fin ? '-' + e.fin : '+'}` : '';
    const cheminLu = e.chemin;
    ajouterFil(e.motif ? '🔎' : (zone !== 'project' ? '💻' : '📖'), `${cheminLu}${plageTxt}`, `${e.sessionId ? badgeSessionHtml(e.sessionId) : ''}<span>${echappeHtml(e.motif || e.outil || 'read')}</span>`, entreeLu ? () => ouvrirFichierParChemin(cheminLu) : null);
    if (entreeLu) {
      const nomCourt = e.chemin === '.' ? '.' : e.chemin.split('/').pop();
      pousserTimeline({ type: 'lu', label: `${nomCourt}${plageTxt}`, chemin: cheminLu, entree: entreeLu, sessionId: e.sessionId || '', outil: e.outil || 'read', motif: e.motif || '', isDir: !!e.isDir || e.outil === 'list_directory', zone: e.zone || zonePourChemin(e.chemin), debut: e.debut || 0, fin: e.fin || 0 });
      dernierEntree = entreeLu;
      dernierEvt = e;
    }
  }
  if (animerPeut(vite) && fanNodes.length) {
    focusPanneau($('#pane-arbre'), sid);
    fanNodes.forEach((el, idx) => {
      setTimeout(() => pulseElement(el, 'arbre-fan-pulse', 650), idx * 28);
    });
    const lblBurst = t('ui.studio.burst_reads', { count: lot.length });
    await deplacerCurseurVers(fanNodes[fanNodes.length - 1], lblBurst, true, false, sid, 0.35, true, false, 'search');
  }
  if (!encore()) return;
  if (dernierEntree && suivreDirect) {
    const e = dernierEvt;
    const nomCourt = e.chemin === '.' ? '.' : e.chemin.split('/').pop();
    const plageTxt = e.debut ? `:${e.debut}${e.fin ? '-' + e.fin : '+'}` : '';
    const lblLu = t('ui.studio.cursor_read', { file: `${nomCourt}${plageTxt}` });
    focusPanneau($('#cadre-editeur'), sid);
    const differeLecture = animerPeut(vite) && !vueMultiActive;
    const ligneCible = await afficherFichierEditeur(dernierEntree, false, { differeLecture, pourLecture: true });
    await animerLectureEditeur(ligneCible, vite, sid, lblLu);
  } else {
    majOngletsEditeur();
  }
}
function voirCapture(capture) {
  if (!capture) return;
  apercuCapture = capture;
  if (ongletInspecteur !== 'apercu') { ongletInspecteur = 'apercu'; majDispositionStudio(); }
  rendreApercuAdaptatif(true);
}
const captureDe = (e, label) => e.capture
  ? { name: e.capture, dims: e.dims || '', click: e.click || null, url: e.url || '', label, server: e.server || '', tool: e.tool || '' }
  : null;
async function jouerExtEvent(e, vite) {
  const cible = e.cible || `${e.server || 'mcp'}/${e.tool || e.outil || 'call'}`;
  majCarteSpatiale('ext', cible, e.sessionId || '');
  ajouterFil('🖥', cible, `${e.sessionId ? badgeSessionHtml(e.sessionId) : ''}<span class="term-badge ${e.ok ? 'ok' : 'ko'}">${e.ok ? 'OK' : 'ERR'}</span>`, e.capture ? () => voirCapture(captureDe(e, cible)) : null);
  pousserTimeline({ type: 'ext', label: cible.slice(0, 32), cible, sessionId: e.sessionId || '', ok: e.ok !== false, capture: e.capture || '', dims: e.dims || '', click: e.click || null, url: e.url || '', server: e.server || '', tool: e.tool || '' });
  if (e.capture) {
    apercuCapture = captureDe(e, cible);
    rendreApercuAdaptatif(true);
  } else if (e.click && apercuCapture) {
    apercuCapture.click = e.click;
    apercuCapture.label = cible;
    rendreApercuAdaptatif(true);
  }
  const mapNode = $('#studio-map [data-map-zone="ext"]');
  if (mapNode && animerPeut(vite)) {
    await deplacerCurseurVers(mapNode, cible.slice(0, 32), true, vite, e.sessionId || '', 0.5, true, false, 'nav');
  }
}
async function jouerWebEvent(e, vite) {
  const cible = e.url || 'web';
  majCarteSpatiale('web', cible, e.sessionId || '');
  ajouterFil('🌐', cible, `${e.sessionId ? badgeSessionHtml(e.sessionId) : ''}<span>${echappeHtml(e.method || 'GET')}</span><span class="term-badge ${e.ok ? 'ok' : 'ko'}">${e.ok ? 'OK' : 'ERR'}</span>`, null);
  pousserTimeline({ type: 'web', label: cible.slice(0, 32), url: cible, method: e.method || 'GET', ok: e.ok !== false, sessionId: e.sessionId || '' });
  const mapNode = $('#studio-map [data-map-zone="web"]');
  if (mapNode && animerPeut(vite)) {
    await deplacerCurseurVers(mapNode, cible.slice(0, 32), true, vite, e.sessionId || '', 0.5, true, false, 'search');
  }
}
async function jouerMetaEvent(e, vite) {
  const zone = e.zone || 'project';
  const icoMap = { git: '🌿', lsp: '🔬', plan: '🗺', skill: '🧩', task: '⚙', host: '💻' };
  const ico = icoMap[zone] || '✦';
  const cible = e.cible || e.outil || zone;
  if (zone === 'host') majCarteSpatiale('host', cible, e.sessionId || '');
  ajouterFil(ico, cible, `${e.sessionId ? badgeSessionHtml(e.sessionId) : ''}<span>${echappeHtml(e.outil || zone)}</span><span class="term-badge ${e.ok ? 'ok' : 'ko'}">${e.ok ? 'OK' : 'ERR'}</span>`, null);
  pousserTimeline({ type: 'meta', label: cible.slice(0, 32), zone, cible, outil: e.outil || zone, ok: e.ok !== false, sessionId: e.sessionId || '' });
  if (animerPeut(vite) && zone === 'host') {
    const mapNode = $('#studio-map [data-map-zone="host"]');
    if (mapNode) await deplacerCurseurVers(mapNode, cible.slice(0, 32), true, vite, e.sessionId || '', 0.5, true, false, 'nav');
  }
}
async function jouerScene() {
  enJeu = true;
  let encore = vueGardee();
  arreterReflexion(false);
  let qDone = 0, qTotal = attente.length;
  const qPill = $('#live-queue-pill'), qTxt = $('#live-queue-txt'), qFill = $('#live-queue-fill');
  const majQueue = () => {
    qTotal = Math.max(qTotal, qDone + attente.length);
    if (!qPill) return;
    if (qTotal >= 2) {
      qPill.hidden = false;
      if (qTxt) qTxt.textContent = t('ui.studio.queue_progress', { done: Math.min(qDone + 1, qTotal), total: qTotal });
      if (qFill) qFill.style.width = `${Math.round((Math.min(qDone + 1, qTotal) / qTotal) * 100)}%`;
    } else {
      qPill.hidden = true;
    }
  };
  majStatutLive(true);
  try {
    while (attente.length) {
      encore = vueGardee();
      majQueue();
      const e = attente.shift(), vite = !animerActif() || attente.length >= RATTRAPAGE;
      const actType = e.type === 'lu' ? 'read' : e.type === 'ecrit' ? 'write' : 'cmd';
      majStatutLive(true, e.sessionId ? [e.sessionId] : [], actType);
      if (e.type === 'lu') {
        // Parallel fan-out when multiple consecutive reads from the same session arrive in a burst
        const burst = [e];
        while (
          burst.length < 12 &&
          attente.length > 0 &&
          attente[0].type === 'lu' &&
          (attente[0].sessionId || '') === (e.sessionId || '')
        ) {
          burst.push(attente.shift());
        }
        if (burst.length >= 2) {
          derniereAction = { type: 'lu', cible: burst[burst.length - 1].chemin, sessionId: e.sessionId || '' };
          await animerEventailLectures(burst, vite);
          qDone += burst.length;
          continue;
        }
        derniereAction = { type: 'lu', cible: e.chemin, sessionId: e.sessionId || '' };
        const zoneLu = e.zone || zonePourChemin(e.chemin);
        majCarteSpatiale(zoneLu, e.chemin, e.sessionId || '');
        if (Array.isArray(e.entrees)) peuplerEntreesArbre(e.entrees);
        const nomCourt = e.chemin === '.' ? '.' : e.chemin.split('/').pop();
        const plageTxt = e.debut ? `:${e.debut}${e.fin ? '-' + e.fin : '+'}` : '';
        const lblLu = e.motif
          ? `${e.outil === 'find_files' ? '🧭' : '🔎'} ${e.motif}`
          : t('ui.studio.cursor_read', { file: `${nomCourt}${plageTxt}` });
        const entreeLu = creerOuMajEntreeLu(e);
        const modeLu = e.motif ? 'search' : 'read';
        setCurseurMode(e.sessionId || '', modeLu);
        const estDir = !!e.isDir || e.outil === 'list_directory';
        const noeudLu = await ouvrirCheminVivant(e.chemin, lblLu, vite || attente.length >= RATTRAPAGE, e.sessionId || '', estDir);
        if (!encore()) continue;
        if (e.motif && noeudLu) pulseElement(noeudLu, 'arbre-match-pulse', 950);
        marquer(e.chemin, 'lu');
        const cheminLu = e.chemin;
        ajouterFil(e.motif ? '🔎' : (zoneLu !== 'project' ? '💻' : '📖'), `${cheminLu}${plageTxt}`, `${e.sessionId ? badgeSessionHtml(e.sessionId) : ''}<span>${echappeHtml(e.motif || e.outil || 'read')}</span>`, entreeLu ? () => ouvrirFichierParChemin(cheminLu) : null);
        if (entreeLu) {
          pousserTimeline({ type: 'lu', label: `${nomCourt}${plageTxt}`, chemin: cheminLu, entree: entreeLu, sessionId: e.sessionId || '', outil: e.outil || 'read', motif: e.motif || '', isDir: estDir, zone: zoneLu, debut: e.debut || 0, fin: e.fin || 0 });
          if (suivreDirect) {
            focusPanneau($('#cadre-editeur'), e.sessionId || '');
            const differeLecture = animerPeut(vite) && attente.length < RATTRAPAGE && !vueMultiActive;
            const ligneCible = await afficherFichierEditeur(entreeLu, false, { differeLecture, pourLecture: true });
            await animerLectureEditeur(ligneCible, vite, e.sessionId || '', lblLu);
          } else majOngletsEditeur();
        }
        if (!vite && attente.length === 0) await pause(25);
      }
      else if (e.type === 'ecrit') {
        derniereAction = { type: 'ecrit', cible: e.chemin, sessionId: e.sessionId || '' };
        majCarteSpatiale(e.zone || zonePourChemin(e.chemin), e.chemin, e.sessionId || '');
        await jouerEcrit(e, vite);
      }
      else if (e.type === 'cmd') {
        derniereAction = { type: 'cmd', cible: e.commande, sessionId: e.sessionId || '' };
        majCarteSpatiale('project', e.commande, e.sessionId || '');
        pousserTimeline({ type: 'cmd', label: e.commande.slice(0, 32), commande: e.commande, sortie: e.sortie || '', ok: e.ok !== false, sessionId: e.sessionId || '', source: e.source || '', devUrl: e.devUrl || '' });
        await jouerCmd(e, vite);
        setCurseurClasse(e.sessionId || '', 'tape', false);
      }
      else if (e.type === 'ext') {
        derniereAction = { type: 'ext', cible: e.cible || '', sessionId: e.sessionId || '' };
        await jouerExtEvent(e, vite);
      }
      else if (e.type === 'web') {
        derniereAction = { type: 'web', cible: e.url || '', sessionId: e.sessionId || '' };
        await jouerWebEvent(e, vite);
      }
      else if (e.type === 'meta') {
        derniereAction = { type: 'meta', cible: e.cible || '', sessionId: e.sessionId || '' };
        await jouerMetaEvent(e, vite);
      }
      qDone++;
    }
  } finally {
    enJeu = false;
    if (qPill) qPill.hidden = true;
    demarrerReflexion();
    majStatutLive(false);
  }
}
function hydraterScene(events, opts = {}) {
  let dernierEntree = null;
  let dernierHtml = '';
  const term = $('#terminal');
  const termFrag = document.createDocumentFragment();
  const sliceEvents = opts.tout ? events : events.slice(opts.archive ? -500 : -50);
  for (const e of sliceEvents) {
    if (e.type === 'lu') {
      const nomCourt = e.chemin === '.' ? '.' : e.chemin.split('/').pop();
      const plageTxt = e.debut ? `:${e.debut}${e.fin ? '-' + e.fin : '+'}` : '';
      let entreeLu = fichiersTouches.get(e.chemin);
      const neuve = entreeLu ? null : entreeLecture(e);
      if (neuve) {
        entreeLu = neuve;
        fichiersTouches.delete(e.chemin);
        fichiersTouches.set(e.chemin, entreeLu);
        ajouterOnglet(e.chemin);
      }
      const cheminLu = e.chemin;
      ajouterFil('📖', `${cheminLu}${plageTxt}`, `${e.sessionId ? badgeSessionHtml(e.sessionId) : ''}<span>${echappeHtml(e.motif || e.outil || 'read')}</span>`, entreeLu ? () => ouvrirFichierParChemin(cheminLu) : null);
      if (entreeLu) {
        pousserTimeline({ type: 'lu', label: `${nomCourt}${plageTxt}`, chemin: cheminLu, entree: entreeLu, sessionId: e.sessionId || '', outil: e.outil || 'read', motif: e.motif || '', isDir: !!e.isDir || e.outil === 'list_directory', zone: e.zone || zonePourChemin(e.chemin), debut: e.debut || 0, fin: e.fin || 0 });
        dernierEntree = entreeLu;
      }
    } else if (e.type === 'ecrit') {
      const entree = construireEntreeEcrit(e);
      fichiersTouches.delete(e.chemin);
      fichiersTouches.set(e.chemin, entree);
      ajouterOnglet(e.chemin);
      const sessBadge = e.sessionId ? badgeSessionHtml(e.sessionId) : '';
      const metaDiff = sessBadge + ((entree.plus || entree.moins) ? `<span class="diff-plus">+${entree.plus}</span><span class="diff-moins">−${entree.moins}</span><span>${echappeHtml(e.outil || '')}</span>` : `<span>${echappeHtml(e.outil || '')}</span>`);
      const cheminFil = e.chemin;
      ajouterFil(e.existe ? (entree.etat === 'n' ? '✨' : '✏️') : '🗑️', cheminFil, metaDiff, () => ouvrirFichierParChemin(cheminFil));
      pousserTimeline({ type: 'ecrit', label: e.chemin.split('/').pop(), chemin: cheminFil, entree, sessionId: e.sessionId || '', outil: e.outil || '', zone: e.zone || zonePourChemin(e.chemin), existe: e.existe !== false });
      if (!trouver(e.chemin) && e.existe) ajouterFichier(e.chemin, false);
      if (apercuBase && /\.(html?|css|js|svg|json)$/i.test(e.chemin)) {
        dernierHtml = /\.html?$/i.test(e.chemin) && e.existe ? e.chemin : (dernierHtml || apercuPage);
      }
      dernierEntree = entree;
    } else if (e.type === 'cmd') {
      nbCmds++;
      ajouterFil('⌨️', e.commande, `${e.sessionId ? badgeSessionHtml(e.sessionId) : ''}<span class="term-badge ${e.ok ? 'ok' : 'ko'}">${e.ok ? 'OK' : 'ERR'}</span>`, () => {
        if (!voirTerminal) $('#toggle-terminal').click();
        $('#terminal').scrollTop = $('#terminal').scrollHeight;
      });
      pousserTimeline({ type: 'cmd', label: e.commande.slice(0, 32), commande: e.commande, sortie: e.sortie || '', ok: e.ok !== false, sessionId: e.sessionId || '', source: e.source || '', devUrl: e.devUrl || '' });
      const bloc = Object.assign(document.createElement('div'), { className: 'term-bloc' });
      bloc.dataset.ok = e.ok ? '1' : '0';
      const entete = Object.assign(document.createElement('div'), { className: 'term-entete' });
      const invite = Object.assign(document.createElement('span'), { className: 'invite' + (e.ok ? '' : ' rate'), textContent: '$ ' + e.commande });
      const badge = Object.assign(document.createElement('span'), { className: 'term-badge ' + (e.ok ? 'ok' : 'ko'), textContent: e.ok ? 'OK' : 'ERR' });
      const corps = Object.assign(document.createElement('div'), { className: 'term-sortie', textContent: (e.sortie || '').replace(/\s+$/, '') });
      entete.append(invite, badge);
      bloc.append(entete, corps);
      termFrag.append(bloc);
      if (e.devUrl) apercuDevUrl = e.devUrl;
    } else if (e.type === 'ext') {
      const cible = e.cible || `${e.server || 'mcp'}/${e.tool || e.outil || 'call'}`;
      majCarteSpatiale('ext', cible, e.sessionId || '');
      ajouterFil('🖥', cible, `${e.sessionId ? badgeSessionHtml(e.sessionId) : ''}<span class="term-badge ${e.ok ? 'ok' : 'ko'}">${e.ok ? 'OK' : 'ERR'}</span>`, e.capture ? () => voirCapture(captureDe(e, cible)) : null);
      if (e.capture) apercuCapture = captureDe(e, cible);
    } else if (e.type === 'web') {
      const cible = e.url || 'web';
      majCarteSpatiale('web', cible, e.sessionId || '');
      ajouterFil('🌐', cible, `${e.sessionId ? badgeSessionHtml(e.sessionId) : ''}<span>${echappeHtml(e.method || 'GET')}</span><span class="term-badge ${e.ok ? 'ok' : 'ko'}">${e.ok ? 'OK' : 'ERR'}</span>`, null);
    } else if (e.type === 'meta') {
      const zone = e.zone || 'project';
      const icoMap = { git: '🌿', lsp: '🔬', plan: '🗺', skill: '🧩', task: '⚙', host: '💻' };
      const cible = e.cible || e.outil || zone;
      if (zone === 'host') majCarteSpatiale('host', cible, e.sessionId || '');
      ajouterFil(icoMap[zone] || '✦', cible, `${e.sessionId ? badgeSessionHtml(e.sessionId) : ''}<span>${echappeHtml(e.outil || zone)}</span>`, null);
    }
  }
  elaguerMemoireFichiers();
  if (nbCmds) {
    $('#term-compte').textContent = t('ui.studio.cmd_count', { count: nbCmds });
    $('#stat-cmds').textContent = String(nbCmds);
    term.append(termFrag);
    while (term.childElementCount > TERMINAL_MAX) term.firstChild.remove();
    filtrerTerminal();
    term.scrollTop = term.scrollHeight;
  }
  $('#stat-modifies').textContent = String([...fichiersTouches.values()].filter(f => f.etat !== 'r').length);
  majListeChangements();
  if (seulementModifies) filtrerArbre();
  if (dernierHtml && apercuBase) { apercuPage = dernierHtml; }
  if (dernierEntree && suivreDirect) afficherFichierEditeur(dernierEntree, false);
  else majOngletsEditeur();
  rendreApercuAdaptatif(false);
}
let dernierSigAcces = '';
let pendingAccessCount = 0;
let blockingAlertsCount = 0;
let audioCtxNotif = null;
const notifsEnvoyees = new Set();
// Alerts the user closed or has seen: kept across reloads, or every idle agent would ring again.
const alertesBloqueIgnorees = new Set();
try { for (const k of JSON.parse(localStorage.getItem('rebound.alertesIgnorees') || '[]')) alertesBloqueIgnorees.add(k); } catch {}
let alertesVives = []; // the live alerts now in #bandeau-bloque, in display order

function ignorerAlertesVives(liste) {
  const cles = new Set(liste.flatMap(a => [a.key, a.notifKey || a.key]));
  for (const a of liste) alertesBloqueIgnorees.add(a.key);
  while (alertesBloqueIgnorees.size > 200) alertesBloqueIgnorees.delete(alertesBloqueIgnorees.values().next().value);
  try { localStorage.setItem('rebound.alertesIgnorees', JSON.stringify([...alertesBloqueIgnorees])); } catch {}
  fermerNotices([...noticesServeur, ...noticesPage].filter(n => cles.has(n.key)));
  evaluerAlertesBlocage(dernierMcp);
}

function jouerCarillon(kind = 'access') {
  if (!notifsActives || EMBED_MODE) return;
  try {
    const Ctx = window.AudioContext || window.webkitAudioContext;
    if (!Ctx) return;
    if (!audioCtxNotif) audioCtxNotif = new Ctx();
    if (audioCtxNotif.state === 'suspended') audioCtxNotif.resume().catch(() => {});
    const now = audioCtxNotif.currentTime;
    const notes = kind === 'blocked' ? [440, 349.23] : [587.33, 880];
    notes.forEach((freq, idx) => {
      const osc = audioCtxNotif.createOscillator();
      const gain = audioCtxNotif.createGain();
      osc.type = 'sine';
      osc.frequency.setValueAtTime(freq, now + idx * 0.12);
      gain.gain.setValueAtTime(0.001, now + idx * 0.12);
      gain.gain.exponentialRampToValueAtTime(0.06, now + idx * 0.12 + 0.02);
      gain.gain.exponentialRampToValueAtTime(0.0001, now + idx * 0.12 + 0.22);
      osc.connect(gain);
      gain.connect(audioCtxNotif.destination);
      osc.start(now + idx * 0.12);
      osc.stop(now + idx * 0.12 + 0.24);
    });
  } catch {}
}

function envoyerNotificationAlerte(key, title, body, opts = {}) {
  if (!notifsActives || EMBED_MODE || !key) return;
  if (notifsEnvoyees.has(key)) return;
  notifsEnvoyees.add(key);
  if (notifsEnvoyees.size > 120) notifsEnvoyees.delete(notifsEnvoyees.values().next().value);
  jouerCarillon(opts.kind || 'access');
  const critical = !!opts.critical;
  // Native window: the Rust tray monitor is the only OS notification emitter.
  if (NATIVE_MODE) return;
  const session = opts.session || '';
  noticesPage.push({ id: Date.now(), title, body, key, session });
  if (noticesPage.length > 20) noticesPage.shift();
  const horsFocus = document.hidden || !document.hasFocus();
  if (!horsFocus && !opts.forceOs) return;
  // Browser mode: one channel only, the browser notification or else the server relay.
  if (typeof Notification !== 'undefined') {
    if (Notification.permission === 'granted') {
      try { new Notification(title, { body, tag: key }); return; } catch {}
    } else if (Notification.permission === 'default') {
      Notification.requestPermission().catch(() => {});
    }
  }
  if (readOnlyAuthMode) return;
  // The server records this alert too: keep its copy only.
  api('notify', { title, body, critical, key, session }).then(() => {
    const i = noticesPage.findIndex(n => n.key === key);
    if (i >= 0) noticesPage.splice(i, 1);
  }).catch(() => {});
}

// In-window notices, so a flashing window says why. They wait for the user, then leave by themselves.
const ALERTE_VUE_MS = 20000; // time an alert stays in front of the user before it leaves
let noticesServeur = [];
const noticesPage = []; // raised by this page when no native window records them
const alertesBandeau = new Map(); // alert key -> { title, session }, as shown by the top banners
let noticesFermees = new Set();
try { noticesFermees = new Set(JSON.parse(localStorage.getItem('rebound.noticesFermees') || '[]')); } catch {}

function fermerNotices(liste) {
  for (const n of liste) noticesFermees.add(n.id);
  noticesFermees = new Set([...noticesFermees].sort((a, b) => a - b).slice(-80));
  try { localStorage.setItem('rebound.noticesFermees', JSON.stringify([...noticesFermees])); } catch {}
}

// Newest first. A notice whose banner is on screen waits, and is over once the user has seen that banner.
function noticesOuvertes() {
  const ouvertes = [...noticesServeur, ...noticesPage].filter(n => !noticesFermees.has(n.id) && !alertesBloqueIgnorees.has(n.key));
  const auBandeau = ouvertes.filter(n => n.key && alertesBandeau.has(n.key));
  if (auBandeau.length && document.hasFocus()) fermerNotices(auBandeau);
  return ouvertes.filter(n => !auBandeau.includes(n)).sort((a, b) => b.id - a.id);
}

function afficherNotices() {
  const zone = $('#notices');
  if (!zone) return;
  const ouvertes = noticesOuvertes();
  const signature = ouvertes.map(n => n.id).join() + '|' + langue;
  if (zone.dataset.sig === signature) return;
  zone.dataset.sig = signature;
  zone.hidden = !ouvertes.length;
  const bouton = (texte, liste) => {
    const b = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: texte });
    b.addEventListener('click', () => { fermerNotices(liste); afficherNotices(); marquerAgents(); });
    return b;
  };
  zone.replaceChildren(...ouvertes.map(n => {
    const ligne = Object.assign(document.createElement('div'), { className: 'bloque-item notice' });
    const texte = Object.assign(document.createElement('div'), { className: 'notice-txt' });
    texte.append(
      Object.assign(document.createElement('strong'), { textContent: `${new Date(n.id).toLocaleTimeString()} · ${n.title}` }),
      Object.assign(document.createElement('span'), { textContent: n.body })
    );
    ligne.append(texte, bouton(t('ui.notices.close'), [n]));
    return ligne;
  }));
  majFilAlertes();
}

// Folded, the alerts take one line whatever their number; "+N" opens the list over the page.
let alertesDepliees = false;

function majFilAlertes() {
  const fil = $('#alertes-fil');
  if (!fil) return;
  const total = fil.querySelectorAll('.bloque-item').length;
  if (!total) alertesDepliees = false;
  fil.hidden = !total;
  fil.classList.toggle('ouverte', alertesDepliees);
  const texte = fil.querySelector('.bloque-txt > :last-child, .notice-txt');
  const coupe = Boolean(texte) && texte.scrollWidth > texte.clientWidth;
  const plus = $('#btn-alertes-plus');
  plus.hidden = total < 2 && !coupe && !alertesDepliees;
  plus.textContent = alertesDepliees ? '\u25b4' : total > 1 ? `+${total - 1}` : '\u2026';
  plus.setAttribute('aria-expanded', String(alertesDepliees));
  const fermer = $('#btn-alertes-fermer');
  fermer.hidden = total < 2;
  fermer.textContent = t('ui.notices.close_all', { count: total });
}

function deplierAlertes(oui) {
  alertesDepliees = oui;
  majFilAlertes();
}

function fermerToutesAlertes() {
  deplierAlertes(false);
  fermerNotices(noticesOuvertes());
  ignorerAlertesVives(alertesVives);
  afficherNotices();
  marquerAgents();
}

// The line on screen leaves once the user had time to read it, then the next one shows. Nothing leaves unseen.
// A broken link or repeated errors stay as long as they last.
let alerteAffichee = '';
let alerteVueMs = 0;

function vieillirAlertes(ms) {
  if (document.hidden || !document.hasFocus() || alertesDepliees || $('#alertes-fil')?.matches(':hover')) return;
  const vive = alertesVives[0];
  const notice = vive ? null : noticesOuvertes()[0];
  const cle = vive ? vive.key : notice ? `notice:${notice.id}` : '';
  if (cle !== alerteAffichee) { alerteAffichee = cle; alerteVueMs = 0; }
  if (!cle || vive?.level === 'err') return;
  alerteVueMs += ms;
  if (alerteVueMs < ALERTE_VUE_MS) return;
  if (vive) ignorerAlertesVives([vive]);
  else fermerNotices([notice]);
  afficherNotices();
  marquerAgents();
}

$('#btn-alertes-plus')?.addEventListener('click', () => deplierAlertes(!alertesDepliees));
$('#btn-alertes-fermer')?.addEventListener('click', fermerToutesAlertes);
$('#alertes-liste')?.addEventListener('click', e => { if (e.target.closest('.bloque-txt, .notice-txt')) deplierAlertes(!alertesDepliees); });
addEventListener('pointerdown', e => { if (alertesDepliees && !e.target.closest('#alertes-fil')) deplierAlertes(false); }, true);
addEventListener('resize', () => majFilAlertes());

// Outlines the card of the agent an alert is about: while its banner shows, or until the agent acts again.
function marquerAgents() {
  const ouvertes = noticesOuvertes();
  const bandeaux = [...alertesBandeau.values()];
  for (const el of document.querySelectorAll('[data-sid]')) {
    const sid = el.dataset.sid;
    const meta = sessionMetaMap.get(sid) || {};
    const titre = String(meta.title || '').trim().toLowerCase();
    const reprise = Date.now() - (Number(meta.idleSec) || 0) * 1000;
    const alerte = bandeaux.find(a => a.session === sid)
      || ouvertes.find(n => n.session && reprise <= n.id + 5000 && (n.session === sid || n.session.trim().toLowerCase() === titre));
    el.classList.toggle('alerte-agent', Boolean(alerte));
    if (alerte) el.dataset.alerte = `\u23f3 ${alerte.title}`;
    else delete el.dataset.alerte;
  }
}

setInterval(() => {
  if (document.hidden || EMBED_MODE) return;
  vieillirAlertes(3000);
  if (readOnlyAuthMode) return;
  api('notices').then(r => {
    noticesServeur = r.notices || [];
    afficherNotices();
    marquerAgents();
  }).catch(() => {});
}, 3000);

// Same key from the solo and multi views: one request alerts once.
function notifierDemandesAcces(port, projet, demandes, sessions) {
  const actives = new Set();
  for (const k of alertesBandeau.keys()) if (k.startsWith(`access:${port}:`)) alertesBandeau.delete(k);
  for (const r of demandes) {
    const cle = `access:${port}:${r.id}`;
    actives.add(cle);
    alertesBandeau.set(cle, { title: t('ui.notif.access_title', { project: projet }), session: r.sessionId || '' });
    if (!notifAgentAsk) continue;
    const agent = libelleSessionAlerte(r.sessionId || '', r, sessions);
    envoyerNotificationAlerte(
      cle,
      t('ui.notif.access_title', { project: projet }),
      t('ui.notif.access_body', { agent, kind: r.kind, target: r.target }),
      { kind: 'access', critical: true, session: r.sessionId || '' }
    );
  }
  for (const k of [...notifsEnvoyees]) {
    if (k.startsWith(`access:${port}:`) && !actives.has(k)) notifsEnvoyees.delete(k);
  }
}

function totalPendingAccessMulti() {
  let n = 0;
  for (const st of multiStates.values()) {
    if (!st.agent && Array.isArray(st.accessRequests)) n += st.accessRequests.length;
  }
  return n;
}

// Answers an access request. A refused or lost answer is said: the agent is still waiting.
async function repondreAcces(id, decision, port) {
  const r = await api('access-decide', { id, decision, port }).catch(e => ({ ok: false, message: e.message }));
  if (!r.ok) toast(r.message || t('ui.err.request_failed'), true);
}

function majTitreFenetre() {
  const parts = [];
  const totalWait = Math.max(pendingAccessCount, totalPendingAccessMulti()) + blockingAlertsCount;
  if (totalWait > 0) parts.push(`⚠ (${totalWait})`);
  const activeCount = (dernierMcp && Array.isArray(dernierMcp.instances)) ? dernierMcp.instances.length : 0;
  if (dernierMcp && dernierMcp.enMarche && dernierMcp.dossier) {
    parts.push(nomDossier(dernierMcp.dossier));
  } else if (activeCount > 0) {
    parts.push(t('ui.title.active', { count: activeCount }));
  }
  parts.push('rebound-mcp');
  document.title = parts.join(' — ');
}

function evaluerAlertesBlocage(m) {
  const box = $('#bandeau-bloque');
  if (!box) return;
  for (const k of alertesBandeau.keys()) if (!k.startsWith('access:')) alertesBandeau.delete(k);
  if (!m || !m.enMarche) {
    blockingAlertsCount = 0;
    alertesVives = [];
    box.dataset.sig = '';
    box.hidden = true;
    box.replaceChildren();
    majFilAlertes();
    majTitreFenetre();
    return;
  }
  const proj = nomDossier(m.dossier);
  const sessList = Array.isArray(m.sessions) ? m.sessions : [];
  const alertes = [];
  const now = Date.now();
  const portKey = m.port || 0;

  // 1. Tunnel error blocks agent website from reaching MCP
  if (m.tunnelErreur) {
    const key = `tunnel:${portKey}:${m.tunnelErreur}`;
    if (!alertesBloqueIgnorees.has(key)) {
      alertes.push({
        key,
        level: 'err',
        ico: '🔌',
        msg: t('ui.notif.tunnel_blocked', { project: proj, err: m.tunnelErreur }),
        action: 'seance',
        notifTitle: t('ui.notif.blocked_title', { project: proj }),
        critical: true,
      });
    }
  }

  // 2. Active tool call stuck (tool-aware threshold: 180s for long-running tools, 90s otherwise)
  const LONG_RUNNING_TOOLS = /^(execute_command|interact_job|run_task|git_push|batch|ext_call|start_job)$/;
  const enCours = Array.isArray(m.enCours) ? m.enCours : [];
  for (const a of enCours) {
    const ms = Number(a.ms || 0) || (a.debut ? Math.max(0, now - Date.parse(a.debut)) : 0);
    const stuckThresholdMs = LONG_RUNNING_TOOLS.test(String(a.outil || '')) ? 180000 : 90000;
    if (ms >= stuckThresholdMs) {
      const sec = Math.round(ms / 1000);
      const agent = libelleSessionAlerte(a.sessionId || '', a, sessList);
      const key = `stuck:${portKey}:${a.sessionId || ''}:${a.id || a.outil}`;
      if (!alertesBloqueIgnorees.has(key)) {
        alertes.push({
          key,
          level: 'warn',
          ico: '⏳',
          msg: t('ui.notif.stuck_call', { agent, tool: a.outil, target: String(a.cible || '').slice(0, 60) || '-', sec }),
          action: 'terminal',
          notifTitle: t('ui.notif.blocked_title', { project: `${proj} · ${agent}` }),
          critical: false,
          session: a.sessionId || '',
        });
      }
    }
  }

  // 3. Repeated consecutive tool errors (per sessionId, >= 4 recent errors within 2 minutes)
  const derniers = Array.isArray(m.derniers) ? m.derniers : [];
  const derniersParSess = new Map();
  for (const d of derniers) {
    const sid = d.sessionId || '_default';
    if (!derniersParSess.has(sid)) derniersParSess.set(sid, []);
    derniersParSess.get(sid).push(d);
  }
  for (const [sid, list] of derniersParSess.entries()) {
    const top = list[0];
    const topId = String(top.id ?? `${top.heure}:${top.outil}`);
    const topTs = top.ts ? Date.parse(top.ts) : NaN;
    const isRecent = Number.isFinite(topTs) ? (now - topTs <= 120000) : false;
    const realSid = sid === '_default' ? '' : sid;
    const agent = libelleSessionAlerte(realSid, top, sessList);

    let streak = 0;
    for (const d of list.slice(0, 6)) {
      if (d.ok === false) streak++;
      else break;
    }
    if (streak >= 4 && isRecent) {
      const key = `errstreak:${portKey}:${sid}:${topId}`;
      if (!alertesBloqueIgnorees.has(key)) {
        alertes.push({
          key,
          level: 'err',
          ico: '🚫',
          msg: t('ui.notif.repeated_errors', { agent, count: streak, tool: top.outil }),
          action: 'seance',
          notifTitle: t('ui.notif.blocked_title', { project: `${proj} · ${agent}` }),
          critical: true,
          notifKey: `errstreak:${portKey}:${realSid}`,
          session: realSid,
        });
      }
    }
  }

  // 4. Configurable agent inactivity alert (Solo + Multi instances)
  if (agentIdleAlertMin > 0) {
    const thresholdSec = agentIdleAlertMin * 60;
    const sources = [];
    const seenPorts = new Set();
    if (m && m.enMarche) {
      sources.push({ port: portKey, proj, mcp: m });
      seenPorts.add(portKey);
    }
    for (const [p, st] of multiStates.entries()) {
      if (seenPorts.has(p) || !st || st.agent || !st.mcp || !st.mcp.enMarche) continue;
      seenPorts.add(p);
      sources.push({ port: p, proj: nomDossier(st.dossier), mcp: st.mcp });
    }
    for (const src of sources) {
      const sList = Array.isArray(src.mcp.sessions) ? src.mcp.sessions : [];
      const activeSet = new Set(
        (Array.isArray(src.mcp.enCours) ? src.mcp.enCours : [])
          .map(a => a && a.sessionId)
          .filter(Boolean)
      );
      for (const s of sList) {
        if (!s || Number(s.calls || 0) <= 0 || Number(s.active || 0) > 0) continue;
        if (s.id && activeSet.has(s.id)) continue;
        const idleSec = calculerIdleSecSession(s, now);
        if (idleSec < thresholdSec) continue;
        const key = `idle:${src.port}:${s.id || ''}:${s.calls}`;
        if (alertesBloqueIgnorees.has(key)) continue;
        const agent = libelleSessionAlerte(s.id || '', s, sList);
        const dur = formaterDureeCompacte(idleSec);
        const tool = s.lastTool || 'MCP';
        alertes.push({
          key,
          level: 'warn',
          ico: '💤',
          msg: t('ui.notif.agent_idle', { agent, dur, tool }),
          action: '',
          notifTitle: t('ui.notif.agent_idle_title', { project: src.proj }),
          critical: false,
          session: s.id || '',
        });
      }
    }
  }

  alertes.sort((a, b) => (a.level === 'err' ? 0 : 1) - (b.level === 'err' ? 0 : 1));
  alertesVives = alertes;
  blockingAlertsCount = alertes.length;
  majTitreFenetre();

  const activeKeys = new Set(alertes.map(a => a.notifKey || a.key));
  for (const k of [...notifsEnvoyees]) {
    if ((k.startsWith('tunnel:') || k.startsWith('stuck:') || k.startsWith('idle:') || k.startsWith('errstreak:')) && !activeKeys.has(k)) {
      notifsEnvoyees.delete(k);
    }
  }
  for (const a of alertes) {
    alertesBandeau.set(a.notifKey || a.key, { title: a.notifTitle, session: a.session || '' });
    envoyerNotificationAlerte(a.notifKey || a.key, a.notifTitle, a.msg, { kind: 'blocked', critical: a.critical, session: a.session });
  }

  const sig = alertes.map(a => `${a.key}:${a.msg}`).join('|') + '|' + langue;
  if (box.dataset.sig === sig) return;
  box.dataset.sig = sig;
  if (!alertes.length) {
    box.hidden = true;
    box.replaceChildren();
    majFilAlertes();
    return;
  }
  box.hidden = false;
  box.classList.toggle('warn', alertes.every(a => a.level === 'warn'));
  box.replaceChildren(...alertes.map(a => {
    const row = Object.assign(document.createElement('div'), { className: 'bloque-item' });
    const txt = Object.assign(document.createElement('div'), { className: 'bloque-txt' });
    txt.append(
      Object.assign(document.createElement('span'), { textContent: a.ico }),
      Object.assign(document.createElement('span'), { textContent: a.msg })
    );
    const acts = Object.assign(document.createElement('div'), { className: 'bloque-acts' });
    if (a.action === 'seance') {
      const b = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn principal', textContent: t('ui.notif.action_open_session') });
      b.addEventListener('click', () => ouvrirOnglet('seance'));
      acts.append(b);
    } else if (a.action === 'terminal') {
      const b = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn principal', textContent: t('ui.notif.action_open_terminal') });
      b.addEventListener('click', () => {
        ouvrirOnglet('studio');
        if (!voirTerminal) $('#toggle-terminal')?.click();
      });
      acts.append(b);
    }
    const bDismiss = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.notif.action_dismiss') });
    bDismiss.addEventListener('click', () => ignorerAlertesVives([a]));
    acts.append(bDismiss);
    row.append(txt, acts);
    return row;
  }));
  majFilAlertes();
}

function afficherDemandesAcces(reqs) {
  const box = $('#bandeau-acces');
  if (!box) return;
  const pending = (reqs || []).filter(r => r && r.status === 'pending');
  pendingAccessCount = pending.length;
  majTitreFenetre();
  const projName = nomDossier((dernierMcp && dernierMcp.dossier) || '');
  const sessList = (dernierMcp && Array.isArray(dernierMcp.sessions)) ? dernierMcp.sessions : [];
  notifierDemandesAcces(instancePort || 0, projName, pending, sessList);
  const projDir = (dernierMcp && dernierMcp.dossier) || '';
  const sig = pending.map(r => `${r.id}:${r.kind}:${r.target}:${r.sessionDisplay || r.sessionId || ''}`).join('|') + '|' + projDir + '|' + langue;
  if (sig === dernierSigAcces) return;
  dernierSigAcces = sig;
  if (!pending.length) { box.hidden = true; box.replaceChildren(); return; }
  box.hidden = false;
  const rows = [], port = instancePort || 0;
  if (pending.length >= 2) {
    const bar = Object.assign(document.createElement('div'), { className: 'acces-batch-bar' });
    const lblWrap = Object.assign(document.createElement('span'), { className: 'acces-batch-lbl' });
    if (projDir) lblWrap.append(creerIconeProjet(projDir, 'acces-proj-ico', 16));
    lblWrap.append(Object.assign(document.createElement('strong'), { textContent: t('ui.access.pending_count', { count: pending.length }) }));
    const acts = Object.assign(document.createElement('div'), { className: 'acces-actions' });
    const mkBatch = (text, decision, cls) => {
      const b = Object.assign(document.createElement('button'), { type: 'button', className: cls, textContent: text });
      b.addEventListener('click', () => avecChargement(b, async () => {
        for (const r of pending) await repondreAcces(r.id, decision, port);
        dernierSigAcces = '';
        sonderScene();
      }));
      return b;
    };
    acts.append(
      mkBatch(t('ui.access.allow_all_session'), 'session', 'mini-btn principal'),
      mkBatch(t('ui.access.deny_all'), 'deny', 'mini-btn danger'),
    );
    bar.append(lblWrap, acts);
    rows.push(bar);
  }
  for (const r of pending) {
    const row = document.createElement('div');
    row.className = 'acces-item';
    const info = document.createElement('div');
    info.className = 'acces-info';
    const cmd = r.program ? ` (${r.program}${r.args && r.args.length ? ' ' + r.args.join(' ') : ''})` : '';
    if (projDir) {
      const pChip = Object.assign(document.createElement('span'), { className: 'acces-proj-chip', title: projDir });
      pChip.append(creerIconeProjet(projDir, 'acces-proj-ico', 14), Object.assign(document.createElement('span'), { textContent: projName }));
      info.append(pChip, document.createTextNode(' '));
    }
    const agent = libelleSessionAlerte(r.sessionId || '', r, sessList);
    if (agent && agent !== 'Agent') {
      const badge = Object.assign(document.createElement('span'), { className: 'sess-tag', textContent: agent });
      const meta = r.sessionId ? infoSession(r.sessionId) : null;
      if (meta && meta.couleur) badge.style.setProperty('--sess-c', meta.couleur);
      info.append(badge, document.createTextNode(' '));
    }
    const strong = Object.assign(document.createElement('strong'), { textContent: `[${r.kind}] ${r.target}${cmd}` });
    const p = Object.assign(document.createElement('span'), { className: 'doux', textContent: ' — ' + (r.reason || '') });
    info.append(strong, p);
    const acts = document.createElement('div');
    acts.className = 'acces-actions';
    const mkBtn = (label, decision, cls) => {
      const b = Object.assign(document.createElement('button'), { type: 'button', className: cls, textContent: label });
      b.addEventListener('click', async () => {
        b.disabled = true;
        await repondreAcces(r.id, decision, port);
        b.disabled = false;
        dernierSigAcces = '';
        sonderScene();
      });
      return b;
    };
    acts.append(
      mkBtn(t('ui.access.allow_session'), 'session', 'mini-btn principal'),
      mkBtn(t('ui.access.allow_always'), 'always', 'mini-btn'),
      mkBtn(t('ui.access.deny'), 'deny', 'mini-btn danger'),
    );
    row.append(info, acts);
    rows.push(row);
  }
  box.replaceChildren(...rows);
  if (!vueMultiActive && ongletActuel === 'studio' && voirCurseur && ANIME && pending[0]) {
    deplacerCurseurVers(box, `[${pending[0].kind}] ${pending[0].target}`, false, true, '', 0.25, true, false, 'access');
  }
}

// The server buffer overflowed before this window read it: say so instead of showing a partial view as complete.
function signalerPerte(nb) {
  const msg = t('ui.studio.lost_events', { count: nb });
  toast(msg, true);
  ajouterFil('⚠️', msg, '', null);
}
async function sonderScene() {
  if (portArrete && portArrete === instancePort) { afficherDemandesAcces([]); return; }
  const encore = vueGardee(), depuis = sceneDepuis;
  const s = await api('scene' + mcpQuery(`depuis=${depuis}&pre=1${!racine || rafraichirArbre ? '&arbre=1' : ''}`));
  // Another project, or events a parallel call already delivered.
  if (!encore() || depuis !== sceneDepuis) return;
  if (s.absent || s.erreur) { racine = null; sceneDepuis = 0; sceneVue = false; afficherDemandesAcces([]); return; }
  if (s.seq < sceneDepuis) { sceneDepuis = 0; sceneVue = false; racine = null; return; }
  if (s.sessions) syncSessionsMeta(s.sessions);
  if (Array.isArray(s.captures) && s.captures.length && !apercuCapture) {
    apercuCapture = { name: s.captures[0].name, dims: '', click: null, url: '', label: s.captures[0].name };
    majBoutonsModeApercu();
  }
  if ((s.skipJail || (Array.isArray(s.roFolders) && s.roFolders.length > 0)) && !carteFermeeManuellement) {
    const mapEl = $('#studio-map');
    if (mapEl && mapEl.hidden) { mapEl.hidden = false; syncToggleMinimap(); }
  }
  afficherDemandesAcces(s.accessRequests || []);
  if (s.arbre) {
    construireArbre(s.arbre, s.arbreCoupe); rafraichirArbre = false;
    if (s.apercu && !apercuPage) {
      const entreeHtml = s.entreeApercu || choisirEntree(s.arbre);
      if (entreeHtml) chargerApercu(s.apercu, entreeHtml, false);
    }
  } else if (s.apercu && !apercuBase) {
    apercuBase = s.apercu;
  }
  sceneDepuis = s.seq;
  if (archiveMode) {
    if (s.evenements && s.evenements.length && archiveMode.liveBackup) {
      archiveMode.liveBackup.bufferedEvents.push(...s.evenements);
      archiveMode.liveBackup.perdus = (archiveMode.liveBackup.perdus || 0) + (s.perdus || 0);
    }
    return;
  }
  if (!sceneVue) {
    sceneVue = true;
    // Hydrate Studio immediately after page refresh (F5) in one fast batch (no freeze, no speed mutation)
    // A file opened before this first answer is the user's choice: the scene must not take its place.
    if (fichierAffiche && !historiqueScene.length) { suivreDirect = false; majBoutonSuivre(); }
    if (s.evenements && s.evenements.length) hydraterScene(s.evenements);
    return;
  }
  if (s.perdus) signalerPerte(s.perdus);
  attente.push(...s.evenements);
  if (!enJeu && attente.length) jouerScene();
}

// ---- Studio Multi-Project Live View ----
const multiStates = new Map();
const multiTileEls = new Map();
const MULTI_FILES_MAX = 12;
const MULTI_LINES_MAX = 180;
const MULTI_FEED_MAX = 24;
const MULTI_CMDS_MAX = 40;
let multiSondeEnCours = false;
let multiTimer = null;
let multiResizeObs = null;
let vueMultiCols = localStorage.getItem('studio_multi_cols') || 'auto';
if (!['auto', '1', '2', '3', '4'].includes(vueMultiCols)) vueMultiCols = 'auto';
let multiOrder = (() => {
  try { const a = JSON.parse(localStorage.getItem('studio_multi_order') || '[]'); return Array.isArray(a) ? a.map(String) : []; }
  catch { return []; }
})();
try { localStorage.removeItem('studio_multi_spans'); } catch {}
let multiDragKey = '';
let seanceTargetPort = 0;
let multiZoomPort = 0;
let multiFilterQuery = '';

// A section is a project (key = its port) or one agent of it (key = "port~agent").
const portDeCle = cle => Number(String(cle).split('~')[0]) || 0;
let seanceTargetCle = 0;
function cleCibleMulti() {
  const p = portCibleSeance();
  if (portDeCle(seanceTargetCle) === p && multiTileEls.has(seanceTargetCle)) return seanceTargetCle;
  const st = multiStates.get(p);
  return st && st.agents.length ? cleAgentMulti(p, st.agents[0]) : p;
}
function portCibleSeance() {
  if (vueMultiActive && peutMulti()) {
    if (seanceTargetPort && instancesConnues.some(i => i.port === seanceTargetPort)) return seanceTargetPort;
    if (instancePort && instancesConnues.some(i => i.port === instancePort)) return instancePort;
    return instancesConnues[0].port || 0;
  }
  return instancePort || (dernierMcp && dernierMcp.port) || 0;
}
function obtenirMcpSeance() {
  if (vueMultiActive && peutMulti()) {
    const p = portCibleSeance();
    const st = multiStates.get(p);
    if (st && st.mcp) return st.mcp;
    if (dernierMcp && dernierMcp.port === p) return dernierMcp;
    const inst = instancesConnues.find(i => i.port === p);
    return inst ? { port: inst.port, dossier: inst.dossier || '', sandbox: !!inst.sandbox, tunnel: '-', appels: 0, erreurs: 0, minutes: 0, taches: [], sessions: [], changements: [] } : null;
  }
  return dernierMcp;
}
function fermerPlansTuilesMulti(saufPort = 0) {
  for (const [p, refs] of multiTileEls.entries()) {
    if (p === saufPort) continue;
    if (refs.tilePlanPop) refs.tilePlanPop.hidden = true;
    if (refs.tilePlan) refs.tilePlan.setAttribute('aria-expanded', 'false');
  }
}
function selectionnerCibleSeanceMulti(cle, opts = {}) {
  const nextPort = portDeCle(cle);
  if (!nextPort) return;
  if (nextPort !== portCibleSeance()) fermerConfirm();
  seanceTargetPort = nextPort;
  seanceTargetCle = cle;
  const choisie = cleCibleMulti();
  for (const [c, refs] of multiTileEls.entries()) refs.root.classList.toggle('selectionne', c === choisie);
  if (typeof majTiroirSeance === 'function') majTiroirSeance();
  const st = multiStates.get(seanceTargetPort);
  if (vueMultiActive && st && !st.mcp) {
    api(`mcp?port=${encodeURIComponent(seanceTargetPort)}&lite=1`).then(m => {
      if (m && m.enMarche) {
        st.mcp = m;
        if (typeof majTiroirSeance === 'function') majTiroirSeance();
        majTuileMulti(st, false);
      }
    }).catch(() => {});
  }
  if (opts && opts.openDrawer) ouvrirSeanceTiroir(true);
}
function basculerZoomTuileMulti(p) {
  multiZoomPort = (p && multiZoomPort === p) ? 0 : p;
  if (multiZoomPort) selectionnerCibleSeanceMulti(multiZoomPort);
  const grid = $('#studio-multi-grid');
  if (grid) grid.classList.toggle('multi-zoomed', !!multiZoomPort);
  for (const [tp, refs] of multiTileEls.entries()) {
    const zoomed = multiZoomPort === tp;
    refs.root.classList.toggle('tile-zoomed', zoomed);
    if (refs.bZoom) {
      refs.bZoom.setAttribute('aria-pressed', String(zoomed));
      refs.bZoom.title = zoomed ? t('ui.studio.multi_zoom_exit_title') : t('ui.studio.multi_zoom_title');
    }
  }
  appliquerGeometrieMulti(true);
}

function cleProjetMulti(instOrSt) {
  const d = (instOrSt && instOrSt.dossier) ? String(instOrSt.dossier).trim().toLowerCase() : '';
  return (d || ('port:' + String((instOrSt && instOrSt.port) || 0))) + (instOrSt && instOrSt.agent ? '~' + instOrSt.agent.cle : '');
}
function sauverLayoutMulti() {
  try {
    localStorage.setItem('studio_multi_cols', vueMultiCols);
    localStorage.setItem('studio_multi_order', JSON.stringify(multiOrder));
  } catch {}
}
function aLayoutMultiPerso() {
  if (vueMultiCols !== 'auto') return true;
  return multiOrder.length > 0;
}
function ordreVisiblesMulti(list) {
  if (!multiOrder.length) return list;
  // A new agent stands with its project, wherever the user put that project.
  const rang = x => {
    const exact = multiOrder.indexOf(cleProjetMulti(x));
    if (exact >= 0) return exact;
    const projet = cleProjetMulti({ dossier: x.dossier, port: x.port });
    const voisin = multiOrder.findIndex(k => k === projet || k.startsWith(projet + '~'));
    return voisin >= 0 ? voisin : 9999;
  };
  return [...list].sort((a, b) => rang(a) - rang(b));
}
function reordonnerTuilesMulti(srcKey, dstKey) {
  if (!srcKey || !dstKey || srcKey === dstKey) return;
  const curKeys = ordreVisiblesMulti(sectionsMulti()).map(cleProjetMulti);
  const from = curKeys.indexOf(srcKey);
  const to = curKeys.indexOf(dstKey);
  if (from < 0 || to < 0) return;
  curKeys.splice(from, 1);
  curKeys.splice(to, 0, srcKey);
  multiOrder = curKeys;
  sauverLayoutMulti();
  majVueMultiUI(false);
  rendreGrilleMulti(false);
}
function reinitialiserLayoutMulti() {
  vueMultiCols = 'auto';
  multiOrder = [];
  sauverLayoutMulti();
  majVueMultiUI(false);
  rendreGrilleMulti(false);
  appliquerGeometrieMulti(true);
}

const cleAgentMulti = (port, agent) => `${port}~${agent.cle}`;
const cleSection = x => x.agent ? cleAgentMulti(x.port, x.agent) : x.port;
const nomAgentMulti = a => {
  const titre = ongletsAgents.get(a.sessions[0].id)?.titre;
  return titre ? `${a.client} · ${titre}` : a.nom || t('ui.studio.agent_unnamed', { client: a.client });
};
// Solo filters on one session: possible for an agent known by a single one.
const filtreSoloDe = st => st.agent && st.agent.ids.length === 1 ? st.agent.ids[0] : undefined;
const MULTI_BRUT_MAX = 120;

// What Multi shows: a project, or each of its agents when it has several.
function sectionsMulti() {
  return instancesConnues.flatMap(inst => {
    const st = multiStates.get(inst.port);
    return st && st.agents.length ? st.agents.map(agent => ({ ...inst, agent })) : [inst];
  });
}
const peutMulti = () => instancesConnues.length >= 2 || sectionsMulti().length >= 2;

// The project as one agent sees it: only what this agent did.
function mcpDeLAgent(m, agents, agent) {
  const sien = x => x && agentDeLAction(agents, x.sessionId || '') === agent;
  const garde = liste => Array.isArray(liste) ? liste.filter(sien) : liste;
  const somme = champ => agent.sessions.reduce((n, s) => n + Number(s[champ] || 0), 0);
  return {
    ...m, sessions: agent.sessions, appels: somme('calls'), erreurs: somme('errors'),
    enCours: garde(m.enCours), derniers: garde(m.derniers), changements: garde(m.changements), taches: garde(m.taches),
    plan: m.plan && (!m.plan.sessionId || sien(m.plan)) ? m.plan : null,
  };
}

function oublierSectionMulti(cle) {
  multiStates.delete(cle);
  const refs = multiTileEls.get(cle);
  if (refs && refs.root && refs.root.isConnected) refs.root.remove();
  multiTileEls.delete(cle);
}

// Starts a section again from the events its project already received.
function rejouerSectionMulti(st, base, scene) {
  for (let i = multiTimeline.length - 1; i >= 0; i--) if (multiTimeline[i].cle === st.cle) multiTimeline.splice(i, 1);
  multiTimelineIdx = Math.min(multiTimelineIdx, multiTimeline.length - 1);
  viderSceneMulti(st);
  ingererSceneMulti(st, { seq: base.seq, arbre: base.tree || undefined, arbreCoupe: base.treeTruncated, apercu: base.apercuBase, entreeApercu: base.apercuPage, accessRequests: scene.accessRequests, evenements: base.brut });
  st.animQueue.length = 0;
}

// One answer of a project: its agents first, then what happened, told to each section it concerns.
function recevoirMulti(inst, mcp, scene) {
  const base = obtenirEtatMulti(inst);
  if (mcp) base.mcp = mcp;
  let actif = !!(mcp && Array.isArray(mcp.enCours) && mcp.enCours.length);
  if (actif) base.lastEventTs = Date.now();
  const avant = base.agents.length;
  if (base.mcp) {
    lireOngletsAgents(base.mcp.sessions);
    base.agents = agentsDuProjet(base.mcp.sessions);
  }
  const gardees = new Set(base.agents.map(a => cleAgentMulti(inst.port, a)));
  for (const c of [...multiStates.keys()]) if (c !== inst.port && portDeCle(c) === inst.port && !gardees.has(c)) oublierSectionMulti(c);
  const s = scene && !scene.absent && !scene.erreur ? scene : null;
  const nouvelles = [];
  for (const agent of base.agents) {
    const neuve = !multiStates.has(cleAgentMulti(inst.port, agent));
    const st = obtenirEtatMulti({ ...inst, agent });
    st.agent = agent;
    st.mcp = mcpDeLAgent(base.mcp, base.agents, agent);
    if (st.mcp.enCours && st.mcp.enCours.length) st.lastEventTs = Date.now();
    if (neuve) nouvelles.push(st);
  }
  if (!avant !== !base.agents.length) {
    if (base.agents.length) {
      const refs = multiTileEls.get(inst.port);
      if (refs) { refs.root.remove(); multiTileEls.delete(inst.port); }
    }
    rejouerSectionMulti(base, { ...base }, s || {});
  }
  for (const st of nouvelles) rejouerSectionMulti(st, base, s || {});
  if (s) {
    if (ingererSceneMulti(base, s)) actif = true;
    if (base.agents.length) base.animQueue.length = 0;
    for (const agent of base.agents) ingererSceneMulti(multiStates.get(cleAgentMulti(inst.port, agent)), s);
  }
  return actif;
}

function viderSceneMulti(st) {
  st.seq = 0;
  st.sceneSeen = false;
  st.files.clear();
  st.tabOrder.length = 0;
  st.feed.length = 0;
  st.cmds.length = 0;
  st.animQueue.length = 0;
  st.tree = null;
  st.treeLoaded = false;
  st.selectedFile = '';
  st.lastCmd = null;
  st.editedCount = 0;
  st.cmdCount = 0;
  st.dirtyCode = true;
  st.dirtyTabs = true;
  st.dirtyFeed = true;
  st.dirtyTree = true;
  st.dirtyTerm = true;
}

function obtenirEtatMulti(inst) {
  const cle = cleSection(inst);
  let st = multiStates.get(cle);
  if (!st) {
    st = {
      cle,
      agent: inst.agent || null, // the agent this section shows, null for a whole project
      agents: [], // on a project: its agents, each in its own section
      brut: [], // on a project: its last events as received
      port: inst.port,
      dossier: inst.dossier || '',
      sandbox: !!inst.sandbox,
      seq: 0,
      sceneSeen: false,
      mcp: null,
      files: new Map(),
      tabOrder: [],
      feed: [],
      cmds: [],
      tree: null,
      treeTruncated: false,
      treeLoaded: false,
      treeFilter: '',
      treeModifiedOnly: false,
      apercuBase: '',
      apercuPage: '',
      apercuLoadedUrl: '',
      apercuDirty: false,
      apercuCapture: null,
      editorMode: modeEditeur,
      inspTab: ongletInspecteur,
      panes: { tree: null, term: null, insp: null },
      selectedFile: '',
      followLive: true,
      lastCmd: null,
      accessRequests: [],
      lastEventTs: 0,
      editedCount: 0,
      cmdCount: 0,
      dirtyCode: true,
      dirtyTabs: true,
      dirtyFeed: true,
      dirtyTree: true,
      dirtyTerm: true,
      dirtyAccess: true,
      animQueue: [],
      animating: false,
      curHideTm: null,
      thinkTm: null,
      codeRenderToken: 0,
    };
    multiStates.set(cle, st);
  } else {
    st.dossier = inst.dossier || st.dossier;
    st.sandbox = !!inst.sandbox;
  }
  return st;
}

let multiGeomMemo = null;

function appliquerGeometrieMulti(force = false) {
  const grid = $('#studio-multi-grid');
  if (!grid || !vueMultiActive) return;
  const tiles = [...grid.querySelectorAll(':scope > .multi-tile')];
  const n = tiles.length;
  if (!n) {
    if (force || !multiGeomMemo || multiGeomMemo.n !== 0) {
      grid.classList.remove('multi-scroll', 'multi-scroll-x');
      grid.style.setProperty('--multi-cols', '1');
      grid.style.setProperty('--multi-rows', '1');
      grid.style.removeProperty('--multi-min-col');
      grid.style.removeProperty('--multi-min-row');
      multiGeomMemo = { n: 0, layout: vueMultiLayout, customCols: vueMultiCols, cols: 1, rows: 1, scrollY: false, scrollX: false, bento: '', gap: 0, minCol: '', minRow: '', W: 0, H: 0, firstEl: null };
    }
    return;
  }

  // Use border-box dimensions so toggling scrollbars never shrinks W/H and triggers ResizeObserver oscillation
  const rect = grid.getBoundingClientRect();
  const W = Math.round(rect.width) || grid.offsetWidth || window.innerWidth;
  const H = Math.round(rect.height) || grid.offsetHeight || Math.max(300, window.innerHeight - 130);
  const firstEl = tiles[0];

  if (!force && multiGeomMemo
    && multiGeomMemo.n === n
    && multiGeomMemo.layout === vueMultiLayout
    && multiGeomMemo.customCols === vueMultiCols
    && multiGeomMemo.firstEl === firstEl
    && Math.abs(multiGeomMemo.W - W) <= 2
    && Math.abs(multiGeomMemo.H - H) <= 2) {
    return;
  }

  const sameTopologyContext = !!(multiGeomMemo && multiGeomMemo.n === n && multiGeomMemo.layout === vueMultiLayout && multiGeomMemo.customCols === vueMultiCols);
  const gap = (W < 640 || H < 460 || n >= 5) ? 6 : 9;

  let cols = 1, rows = n, scrollY = false, scrollX = false, minCol = '', minRow = '';
  if (vueMultiLayout === 'cols') {
    const minColW = 240;
    const fitCols = Math.max(1, Math.floor((W + gap) / (minColW + gap)));
    if (n <= fitCols) {
      cols = n;
      rows = 1;
    } else {
      cols = n;
      rows = 1;
      scrollX = true;
      minCol = Math.max(240, Math.round(W / Math.min(3, fitCols))) + 'px';
    }
  } else if (vueMultiLayout === 'rows') {
    const minRowH = 145;
    cols = 1;
    rows = n;
    if ((H - gap * (n - 1)) / n < minRowH) {
      scrollY = true;
      minRow = minRowH + 'px';
    }
  } else if (vueMultiCols !== 'auto') {
    cols = Math.max(1, Math.min(4, Number(vueMultiCols) || 2));
    rows = Math.max(1, Math.ceil(n / cols));
    const minRowH = 155;
    if ((H - gap * (rows - 1)) / rows < minRowH) {
      scrollY = true;
      minRow = minRowH + 'px';
    }
  } else if (n === 2 && W >= 740 && W >= H * 0.82) {
    // Two projects on medium/wide or near-square viewports read much better as two full-height columns than two flat ribbons
    cols = 2;
    rows = 1;
  } else {
    // Smart adaptive solver with hysteresis: adapts cleanly to portrait, square, and landscape shapes
    const minW = W < 440 ? 140 : (W < 560 ? 175 : 210);
    const minH = H < 420 ? 115 : 135;
    const targetRatio = W < H * 0.88 ? 0.85 : (W < H * 1.35 ? 1.0 : 1.25);
    const prevCols = sameTopologyContext && !multiGeomMemo.scrollY ? multiGeomMemo.cols : 0;
    const prevRows = sameTopologyContext && !multiGeomMemo.scrollY ? multiGeomMemo.rows : 0;
    let best = null;
    for (let c = 1; c <= n; c++) {
      const r = Math.ceil(n / c);
      const tw = (W - gap * (c - 1)) / c;
      const th = (H - gap * (r - 1)) / r;
      if (tw < minW || th < minH) continue;
      const ratio = tw / Math.max(1, th);
      const ratioPenalty = Math.exp(-Math.pow(Math.log(ratio / targetRatio), 2) * 0.55);
      const wasted = (c * r - n) / (c * r);
      const effArea = Math.min(tw, th * 2.5) * Math.min(th, tw * 2.0);
      let score = effArea * (0.62 + 0.38 * ratioPenalty) * (1 - wasted * 0.14);
      if (c === prevCols && r === prevRows) score *= 1.08;
      if (!best || score > best.score) best = { cols: c, rows: r, score };
    }
    if (best) {
      cols = best.cols;
      rows = best.rows;
    } else {
      cols = Math.max(1, Math.min(n, Math.floor((W + gap) / (minW + gap))));
      rows = Math.ceil(n / cols);
      scrollY = true;
      minRow = Math.max(150, minH + 20) + 'px';
    }
  }

  // Zero-hole Bento spanning with aspect-ratio hysteresis when fitting all tiles in viewport
  let bento = '';
  if (vueMultiCols === 'auto' && !scrollY && !scrollX && cols * rows > n && cols >= 2 && rows >= 2) {
    const extra = cols * rows - n;
    if (extra === 1 && cols === 2 && rows === 2) {
      const wasRow = sameTopologyContext && multiGeomMemo.bento === 'row:2';
      const ratioThreshold = wasRow ? 1.04 : 1.18;
      bento = (W >= H * ratioThreshold) ? 'row:2' : 'col:2';
    } else if (extra > 0 && extra < cols) {
      bento = `col:${extra + 1}`;
    }
  }

  const unchanged = !force && multiGeomMemo
    && multiGeomMemo.n === n
    && multiGeomMemo.layout === vueMultiLayout
    && multiGeomMemo.customCols === vueMultiCols
    && multiGeomMemo.cols === cols
    && multiGeomMemo.rows === rows
    && multiGeomMemo.scrollY === scrollY
    && multiGeomMemo.scrollX === scrollX
    && multiGeomMemo.bento === bento
    && multiGeomMemo.gap === gap
    && multiGeomMemo.minCol === minCol
    && multiGeomMemo.minRow === minRow
    && multiGeomMemo.firstEl === firstEl;

  multiGeomMemo = { n, layout: vueMultiLayout, customCols: vueMultiCols, cols, rows, scrollY, scrollX, bento, gap, minCol, minRow, W, H, firstEl };
  if (unchanged) return;

  grid.style.setProperty('--multi-gap', gap + 'px');
  if (minCol) grid.style.setProperty('--multi-min-col', minCol);
  if (minRow) grid.style.setProperty('--multi-min-row', minRow);
  grid.classList.toggle('multi-scroll', scrollY);
  grid.classList.toggle('multi-scroll-x', scrollX);
  grid.style.setProperty('--multi-cols', String(cols));
  grid.style.setProperty('--multi-rows', String(rows));

  for (const el of tiles) {
    el.style.gridColumn = '';
    el.style.gridRow = '';
  }
  if (bento === 'row:2') {
    tiles[0].style.gridRow = 'span 2';
  } else if (bento.startsWith('col:')) {
    tiles[0].style.gridColumn = `span ${bento.slice(4)}`;
  }
}

function brancherResizeMulti() {
  if (multiResizeObs) return;
  const grid = $('#studio-multi-grid');
  if (!grid || typeof ResizeObserver === 'undefined') return;
  let rafId = 0;
  multiResizeObs = new ResizeObserver(() => {
    if (!vueMultiActive) return;
    if (rafId) cancelAnimationFrame(rafId);
    rafId = requestAnimationFrame(() => {
      rafId = 0;
      appliquerGeometrieMulti();
    });
  });
  multiResizeObs.observe(grid);
}

function majStatutGlobalMulti() {
  if (!vueMultiActive) return;
  const sections = sectionsMulti();
  const total = sections.length;
  let actifs = 0, totalAgents = 0, earliestStart = 0;
  for (const section of sections) {
    const st = multiStates.get(cleSection(section));
    const list = (st && st.mcp && Array.isArray(st.mcp.enCours)) ? st.mcp.enCours : [];
    const n = list.length;
    if (n > 0) {
      actifs++;
      totalAgents += n;
      const t0 = debutAppelMs(list[0], `p:${st.cle}:${cleAppelActif(list[0])}`);
      if (!earliestStart || t0 < earliestStart) earliestStart = t0;
    }
  }
  if (actifs > 0) {
    multiLiveStartedAt = earliestStart || multiLiveStartedAt || Date.now();
  } else {
    multiLiveStartedAt = 0;
  }
  const zone = $('#zone-studio');
  if (zone) {
    zone.classList.toggle('travaille', actifs > 0);
    zone.classList.toggle('multi-actif', actifs >= 2);
  }
  if ($('#badge-studio')) $('#badge-studio').hidden = actifs === 0;
  const chronoEl = $('#live-chrono');
  if (chronoEl) {
    if (actifs > 0 && multiLiveStartedAt > 0) {
      chronoEl.hidden = false;
      chronoEl.textContent = formaterChronoActif(multiLiveStartedAt);
    } else {
      chronoEl.hidden = true;
      chronoEl.textContent = '';
    }
  }
  const agentsPill = $('#barre-agents-pill');
  if (agentsPill) {
    agentsPill.hidden = totalAgents < 2;
    agentsPill.classList.toggle('au-travail', totalAgents >= 2);
    agentsPill.classList.toggle('multi-sess', totalAgents >= 2);
    if (totalAgents >= 2) {
      const nextSig = `multi:${totalAgents}`;
      if (agentsPill.dataset.sig !== nextSig) {
        agentsPill.dataset.sig = nextSig;
        agentsPill.innerHTML = `${GEAR_SVG_HTML}<span class="barre-agents-count">${totalAgents}</span>`;
      }
      agentsPill.title = t('ui.bar.agents_active', { count: totalAgents });
    } else if (agentsPill.dataset.sig) {
      agentsPill.dataset.sig = '';
    }
  }
  if ($('#live-texte')) {
    const cle = sections.some(x => x.agent) ? 'ui.studio.multi_status_agents' : 'ui.studio.multi_status';
    $('#live-texte').textContent = t(`${cle}_${actifs > 0 ? 'active' : 'idle'}`, { active: actifs, total });
  }
}

function majVueMultiUI(forceRender = false) {
  const canMulti = peutMulti();
  const sw = $('#studio-vue-switch');
  if (sw) sw.hidden = !canMulti;
  if ($('#studio-multi-count')) $('#studio-multi-count').textContent = String(sectionsMulti().length);
  const nextActive = canMulti && vueMultiPref;
  const changed = nextActive !== vueMultiActive;
  vueMultiActive = nextActive;

  const zone = $('#zone-studio');
  const grid = $('#studio-multi-grid');
  const ctrls = $('#studio-multi-controls');
  if (zone) zone.classList.toggle('vue-multi', vueMultiActive);
  document.body.classList.toggle('vue-studio-multi', vueMultiActive);
  if (grid) grid.hidden = !vueMultiActive;
  if (ctrls) ctrls.hidden = !vueMultiActive;
  if (changed) recadrerFilm();
  if ($('#studio-vue-solo')) $('#studio-vue-solo').setAttribute('aria-pressed', String(!vueMultiActive));
  if ($('#studio-vue-multi')) $('#studio-vue-multi').setAttribute('aria-pressed', String(vueMultiActive));
  if (vueMultiActive && $('#studio-multi-dot')) $('#studio-multi-dot').hidden = true;
  for (const b of document.querySelectorAll('[data-multi-layout]')) {
    b.setAttribute('aria-pressed', String(b.dataset.multiLayout === vueMultiLayout));
  }
  const colsPicker = $('#multi-cols-picker');
  if (colsPicker) colsPicker.hidden = vueMultiLayout !== 'grid';
  for (const b of document.querySelectorAll('[data-multi-cols]')) {
    b.setAttribute('aria-pressed', String(b.dataset.multiCols === vueMultiCols));
  }
  if ($('#studio-multi-reset')) $('#studio-multi-reset').hidden = !aLayoutMultiPerso();
  if ($('#studio-multi-actifs')) $('#studio-multi-actifs').setAttribute('aria-pressed', String(vueMultiActifsSeulement));

  if (vueMultiActive) {
    brancherResizeMulti();
    arreterReflexion(false);
    effacerCurseurs();
    majPlanStudio(null);
    if (changed || forceRender) rendreGrilleMulti(true);
    appliquerGeometrieMulti();
    majStatutGlobalMulti();
  } else if (changed) {
    if (multiZoomPort) {
      multiZoomPort = 0;
      if (grid) grid.classList.remove('multi-zoomed');
    }
    fermerPlansTuilesMulti(0);
    effacerFocusTimelineMulti();
    for (const [p, refs] of multiTileEls.entries()) cacherCurseurTuile(refs, multiStates.get(p));
    majStatutLive(false, [], '');
    majPlanStudio(dernierMcp ? dernierMcp.plan : null);
  }
  if (changed && typeof majBarreTimeline === 'function') majBarreTimeline();
  if (typeof majTiroirSeance === 'function') majTiroirSeance();
  if (typeof majModeIdeUI === 'function') majModeIdeUI();
  if (typeof syncFluxMultiSSE === 'function') syncFluxMultiSSE();
}

function basculerVueMulti(oui) {
  if (oui && !peutMulti()) return;
  vueMultiPref = !!oui;
  localStorage.setItem('studio_vue_multi', vueMultiPref ? '1' : '0');
  sauverPrefs({ studioMulti: vueMultiPref });
  majVueMultiUI(true);
  if (vueMultiActive) {
    if (typeof arreterReplay === 'function') arreterReplay(true);
    if (!multiSseSource) sonderMultiMaintenant();
  } else {
    sonder();
    sonderScene();
  }
}

function focusProjetDepuisMulti(port, filtre = sessionFiltre) {
  if (!port) return;
  const voulu = filtre !== sessionFiltre;
  const change = port !== instancePort || filtre !== sessionFiltre;
  vueMultiPref = false;
  localStorage.setItem('studio_vue_multi', '0');
  sauverPrefs({ studioMulti: false });
  if (change) choisirProjet(port, { filtre: port !== instancePort && !voulu ? '' : filtre });
  majVueMultiUI(false);
  sonder();
  sonderScene();
}

function majMultiInstances(insts) {
  const list = Array.isArray(insts) ? insts : [];
  const prevSig = instancesConnues.map(i => `${i.port}:${i.dossier}:${i.sandbox}`).join('|');
  const nextSig = list.map(i => `${i.port}:${i.dossier}:${i.sandbox}`).join('|');
  instancesConnues = list;

  const alivePorts = new Set(list.map(i => i.port));
  for (const p of [...multiStates.keys()]) {
    if (!alivePorts.has(portDeCle(p))) multiStates.delete(p);
  }
  for (const [p, refs] of [...multiTileEls.entries()]) {
    if (!alivePorts.has(portDeCle(p))) {
      if (refs.root && refs.root.isConnected) refs.root.remove();
      multiTileEls.delete(p);
    }
  }
  for (const inst of list) obtenirEtatMulti(inst);

  if (dernierMcp && dernierMcp.port && multiStates.has(dernierMcp.port)) {
    recevoirMulti(list.find(i => i.port === dernierMcp.port), dernierMcp, null);
  }
  majVueMultiUI(prevSig !== nextSig);
  if (typeof syncFluxMultiSSE === 'function') syncFluxMultiSSE(prevSig !== nextSig);
  if (vueMultiActive && prevSig !== nextSig && !multiSseSource) sonderMultiMaintenant();
}

function ingererSceneMulti(st, s) {
  if (!s || s.absent || s.erreur) return false;
  const agents = st.agent ? multiStates.get(st.port).agents : [];
  const deCetteSection = x => !st.agent || agentDeLAction(agents, x.sessionId || '') === st.agent;
  if (typeof s.seq === 'number' && s.seq < st.seq) {
    viderSceneMulti(st);
    st.brut = [];
  }
  if (Array.isArray(s.arbre)) {
    st.tree = s.arbre.slice();
    st.treeTruncated = !!s.arbreCoupe;
    st.treeLoaded = true;
    st.dirtyTree = true;
    if (s.apercu && !st.apercuPage) {
      const entreeHtml = s.entreeApercu || choisirEntree(s.arbre);
      if (entreeHtml) {
        st.apercuBase = s.apercu;
        st.apercuPage = entreeHtml;
        st.apercuDirty = true;
      }
    }
  } else if (s.apercu && !st.apercuBase) {
    st.apercuBase = s.apercu;
  }
  const reqs = Array.isArray(s.accessRequests) ? s.accessRequests.filter(r => r && r.status === 'pending' && deCetteSection(r)) : [];
  const prevReqSig = st.accessRequests.map(r => r.id).join(',');
  const nextReqSig = reqs.map(r => r.id).join(',');
  if (prevReqSig !== nextReqSig) {
    st.accessRequests = reqs;
    st.dirtyAccess = true;
    majTitreFenetre();
  }
  const multiSessList = Array.isArray(s.sessions) ? s.sessions : ((st.mcp && Array.isArray(st.mcp.sessions)) ? st.mcp.sessions : []);
  if (!st.agent) notifierDemandesAcces(st.port, nomDossier(st.dossier), reqs, multiSessList);
  if (st.tabOrder.length > 4) {
    for (let i = 4; i < st.tabOrder.length; i++) {
      const stalePath = st.tabOrder[i];
      if (stalePath === st.selectedFile) continue;
      const stale = st.files.get(stalePath);
      if (stale) {
        stale.lignesHtml = null;
        stale.avant = null;
        stale.apres = null;
      }
    }
  }
  const prevSeq = st.seq;
  const wasSeen = st.sceneSeen;
  st.sceneSeen = true;
  const rawEvs = Array.isArray(s.evenements) ? s.evenements : [];
  const neufs = prevSeq > 0
    ? rawEvs.filter(e => !e || typeof e.seq !== 'number' || e.seq > prevSeq)
    : rawEvs;
  if (!st.agent && rawEvs !== st.brut) st.brut = [...st.brut, ...neufs].slice(-MULTI_BRUT_MAX);
  const evs = st.agent ? neufs.filter(e => e && deCetteSection(e)) : neufs;
  if (typeof s.seq === 'number' && s.seq > st.seq) st.seq = s.seq;
  if (!evs.length) return false;

  let touched = false;
  for (const e of evs) {
    if (e.type === 'lu') {
      let entree = st.files.get(e.chemin);
      const neuve = entree ? null : entreeLecture(e);
      if (neuve) {
        entree = neuve;
        st.files.set(e.chemin, entree);
        const idx = st.tabOrder.indexOf(e.chemin);
        if (idx !== -1) st.tabOrder.splice(idx, 1);
        st.tabOrder.unshift(e.chemin);
        if (st.tabOrder.length > MULTI_FILES_MAX) {
          const drop = st.tabOrder.pop();
          st.files.delete(drop);
        }
      } else if (entree) majEntreeLecture(entree, e);
      if (entree) {
        if (st.followLive || !st.selectedFile) st.selectedFile = e.chemin;
        st.dirtyTabs = true;
        st.dirtyCode = true;
        st.dirtyTree = true;
        touched = true;
      }
      const plage = e.debut ? `:${e.debut}${e.fin ? '-' + e.fin : '+'}` : '';
      st.feed.unshift({ ico: '📖', txt: (e.chemin.split('/').pop() || e.chemin) + plage, meta: e.outil || 'read', chemin: e.chemin });
      if (st.feed.length > MULTI_FEED_MAX) st.feed.pop();
      st.dirtyFeed = true;
      const evTs = (e.ts && Number.isFinite(Date.parse(e.ts))) ? Date.parse(e.ts) : Date.now();
      pousserTimelineMulti(st, {
        type: 'lu',
        ts: evTs,
        chemin: e.chemin,
        entree: entree ? Object.assign({}, entree) : null,
        debut: e.debut || 0,
        fin: e.fin || 0,
        outil: e.outil || 'read_file',
        label: (e.chemin.split('/').pop() || e.chemin) + plage,
      });
    } else if (e.type === 'ecrit') {
      const entree = construireEntreeEcrit(e);
      st.files.delete(e.chemin);
      st.files.set(e.chemin, entree);
      const idx = st.tabOrder.indexOf(e.chemin);
      if (idx !== -1) st.tabOrder.splice(idx, 1);
      st.tabOrder.unshift(e.chemin);
      if (st.tabOrder.length > MULTI_FILES_MAX) {
        const drop = st.tabOrder.pop();
        st.files.delete(drop);
      }
      if (Array.isArray(st.tree)) {
        const ti = st.tree.indexOf(e.chemin);
        if (e.existe && ti === -1) st.tree.push(e.chemin);
        else if (!e.existe && ti !== -1) st.tree.splice(ti, 1);
      }
      if (st.apercuBase && /\.(html?|css|js|svg|json)$/i.test(e.chemin)) {
        const cibleHtml = /\.html?$/i.test(e.chemin) && e.existe ? e.chemin : st.apercuPage;
        if (cibleHtml) {
          st.apercuCapture = null;
          st.apercuPage = cibleHtml;
          st.apercuDirty = true;
        }
      }
      st.editedCount = [...st.files.values()].filter(f => f.etat !== 'r').length;
      if (st.followLive || !st.selectedFile) st.selectedFile = e.chemin;
      st.dirtyTabs = true;
      st.dirtyCode = true;
      st.dirtyTree = true;
      const meta = (entree.plus || entree.moins) ? `+${entree.plus}/-${entree.moins}` : (e.outil || 'edit');
      st.feed.unshift({ ico: e.existe ? (entree.etat === 'n' ? '✨' : '✏️') : '🗑️', txt: e.chemin.split('/').pop() || e.chemin, meta, chemin: e.chemin });
      if (st.feed.length > MULTI_FEED_MAX) st.feed.pop();
      st.dirtyFeed = true;
      const evTs = (e.ts && Number.isFinite(Date.parse(e.ts))) ? Date.parse(e.ts) : Date.now();
      pousserTimelineMulti(st, {
        type: 'ecrit',
        ts: evTs,
        chemin: e.chemin,
        entree: Object.assign({}, entree),
        existe: e.existe,
        outil: e.outil || 'edit',
        label: e.chemin.split('/').pop() || e.chemin,
      });
      touched = true;
    } else if (e.type === 'cmd') {
      st.cmdCount++;
      const cmdObj = {
        commande: e.commande || '',
        ok: !!e.ok,
        running: false,
        sortie: (e.sortie || '').replace(/\s+$/, ''),
        time: new Date().toLocaleTimeString().slice(0, 8),
      };
      st.lastCmd = cmdObj;
      st.cmds.push(cmdObj);
      if (st.cmds.length > MULTI_CMDS_MAX) st.cmds.shift();
      st.dirtyTerm = true;
      st.feed.unshift({ ico: '⌨️', txt: e.commande || 'cmd', meta: e.ok ? 'OK' : 'ERR', chemin: '' });
      if (st.feed.length > MULTI_FEED_MAX) st.feed.pop();
      st.dirtyFeed = true;
      const evTs = (e.ts && Number.isFinite(Date.parse(e.ts))) ? Date.parse(e.ts) : Date.now();
      pousserTimelineMulti(st, {
        type: 'cmd',
        ts: evTs,
        commande: e.commande || '',
        ok: !!e.ok,
        sortie: (e.sortie || '').replace(/\s+$/, ''),
        label: e.commande || 'cmd',
      });
      touched = true;
    } else if (e.type === 'ext' || e.type === 'web' || e.type === 'meta') {
      const ico = e.type === 'ext' ? '🖥' : e.type === 'web' ? '🌐' : '✦';
      const txt = e.cible || e.url || e.outil || e.type;
      st.feed.unshift({ ico, txt, meta: e.ok === false ? 'ERR' : (e.zone || e.type), chemin: '' });
      if (st.feed.length > MULTI_FEED_MAX) st.feed.pop();
      st.dirtyFeed = true;
      if (e.capture) {
        st.apercuCapture = { name: e.capture, dims: e.dims || '', url: e.url || '', label: txt };
        st.apercuDirty = true;
      }
      const evTs = (e.ts && Number.isFinite(Date.parse(e.ts))) ? Date.parse(e.ts) : Date.now();
      pousserTimelineMulti(st, {
        type: e.type,
        ts: evTs,
        cible: txt,
        url: e.url || '',
        zone: e.zone || '',
        capture: e.capture || '',
        dims: e.dims || '',
        ok: e.ok !== false,
        label: txt,
      });
      touched = true;
    }
  }
  // After the events, so the warning stays at the top of the capped feed
  if (s.perdus && prevSeq > 0) {
    const msg = t('ui.studio.lost_events', { count: s.perdus });
    if (!st.agent) toast(`${nomDossier(st.dossier)} · ${msg}`, true);
    st.feed.unshift({ ico: '⚠️', txt: msg, meta: '', chemin: '' });
    if (st.feed.length > MULTI_FEED_MAX) st.feed.pop();
    st.dirtyFeed = true;
  }
  if (touched && !wasSeen) {
    let latestTs = 0;
    for (const e of evs) {
      if (e && e.ts) {
        const parsed = Date.parse(e.ts);
        if (Number.isFinite(parsed) && parsed > latestTs) latestTs = parsed;
      }
    }
    if (latestTs > st.lastEventTs) st.lastEventTs = latestTs;
  }
  if (touched && wasSeen) {
    st.lastEventTs = Date.now();
    if (vueMultiActive && ongletActuel === 'studio' && animerActif() && multiLiveFollow && !tlReplayActif) {
      for (const e of evs.slice(-12)) {
        if (e.type === 'lu' || e.type === 'ecrit' || e.type === 'cmd' || e.type === 'ext' || e.type === 'web' || e.type === 'meta') {
          st.animQueue.push(e);
        }
      }
      if (st.animQueue.length > 16) st.animQueue.splice(0, st.animQueue.length - 16);
    }
  }
  if (touched && vueMultiActive && typeof majBarreTimeline === 'function') majBarreTimeline();
  return touched;
}

function setCurseurTuileMode(refs, mode = 'nav', verdict = '', verdictCls = '') {
  const cur = refs && refs.cursor;
  if (!cur) return;
  const m = CURSEUR_MODE_ICOS[mode] ? mode : 'nav';
  cur.dataset.mode = m;
  const ico = cur.querySelector('.agent-bulle-ico');
  if (ico) ico.textContent = CURSEUR_MODE_ICOS[m];
  const v = cur.querySelector('.agent-bulle-verdict');
  if (v) {
    if (verdict) {
      v.textContent = verdict;
      v.className = 'agent-bulle-verdict ' + (verdictCls || 'ok');
      v.hidden = false;
      clearTimeout(cur._verdictTm);
      cur._verdictTm = setTimeout(() => { if (v.isConnected) v.hidden = true; }, 1100);
    } else if (verdict === null) {
      v.hidden = true;
    }
  }
}

function ondeClicTuile(refs, x, y) {
  if (!ANIME || !refs || !refs.ondes) return;
  const o = Object.assign(document.createElement('span'), { className: 'agent-onde' });
  o.style.left = Math.round(x) + 'px';
  o.style.top = Math.round(y) + 'px';
  refs.ondes.append(o);
  setTimeout(() => o.remove(), 460);
}

function cacherCurseurTuile(refs, st) {
  if (st) {
    clearTimeout(st.curHideTm); st.curHideTm = null;
    clearTimeout(st.thinkTm); st.thinkTm = null;
  }
  if (!refs || !refs.cursor) return;
  refs.root.classList.remove('pense');
  refs.cursor.classList.remove('pret', 'tape', 'pense', 'clic');
  refs.cursor.classList.add('sortie');
  if (refs.codePin) majPinTuileMulti(refs, st);
}

function programmerReposCurseurTuile(refs, st, modeApres = '') {
  if (!refs || !refs.cursor || !st) return;
  clearTimeout(st.curHideTm);
  clearTimeout(st.thinkTm);
  if (modeApres === 'read' || modeApres === 'edit') {
    refs.root.classList.add('pense');
    refs.cursor.classList.remove('tape');
    refs.cursor.classList.add('pense');
    setCurseurTuileMode(refs, 'think');
    st.thinkTm = setTimeout(() => {
      refs.root.classList.remove('pense');
      refs.cursor.classList.remove('pense');
      cacherCurseurTuile(refs, st);
    }, modeApres === 'read' ? 5000 : 2800);
  } else {
    st.curHideTm = setTimeout(() => cacherCurseurTuile(refs, st), 1500);
  }
}

async function deplacerCurseurTuile(refs, st, el, label, opts = {}) {
  if (!voirCurseur || !ANIME || !vueMultiActive || ongletActuel !== 'studio' || !refs || !refs.cursor || !el || !el.isConnected) return;
  const tile = refs.root, cur = refs.cursor;
  // Layout reads grouped before writes (see deplacerCurseurVers).
  const tr = tile.getBoundingClientRect(), er = el.getBoundingClientRect();
  if ((!tr.width && !tr.height) || (!er.width && !er.height)) return;
  const scrollParent = el.closest('.multi-tile-code, .multi-side-feed');
  const sr = scrollParent ? scrollParent.getBoundingClientRect() : null;
  const mainEl = tile.querySelector('.multi-tile-main');
  const mainTop = mainEl ? mainEl.getBoundingClientRect().top : null;
  clearTimeout(st.curHideTm); st.curHideTm = null;
  clearTimeout(st.thinkTm); st.thinkTm = null;
  tile.classList.remove('pense');
  cur.hidden = false;
  cur.classList.remove('repos', 'sortie', 'pense');
  if (!opts.garderTape) cur.classList.remove('tape');
  if (opts.mode) setCurseurTuileMode(refs, opts.mode);
  if (refs.codePin) refs.codePin.hidden = true;
  const txt = cur.querySelector('.agent-bulle-txt');
  if (label && txt && txt.textContent !== label) txt.textContent = label;

  const ratioX = opts.ratioX ?? 0.3;
  let targetTop = er.top + er.height * 0.5;
  if (sr) targetTop = Math.max(sr.top + 10, Math.min(sr.bottom - 10, targetTop));
  const minY = mainTop !== null ? Math.max(8, mainTop - tr.top + 8) : 8;
  const x = Math.max(8, Math.min(tr.width - 34, er.left - tr.left + Math.min(er.width * ratioX, 130)));
  const y = Math.max(minY, Math.min(tr.height - 26, targetTop - tr.top));
  const hasPrev = cur.dataset.cx !== undefined && cur.dataset.cy !== undefined;
  const prevX = hasPrev ? Number(cur.dataset.cx) : x;
  const prevY = hasPrev ? Number(cur.dataset.cy) : y;
  cur.dataset.cx = String(Math.round(x));
  cur.dataset.cy = String(Math.round(y));
  const dist = Math.hypot(x - prevX, y - prevY);
  const durMs = dureeCurseur(dist, { profil: 'multi', vite: opts.vite, vitesse: vitesseStudio, override: opts.durOverride });
  cur.classList.toggle('flip-x', x > tr.width - 175);
  cur.classList.toggle('flip-y', y > tr.height - 56);
  if (!hasPrev) {
    cur.style.transition = 'none';
    cur.style.transform = `translate3d(${Math.round(x)}px, ${Math.round(y)}px, 0)`;
    cur.classList.add('pret');
    requestAnimationFrame(() => { if (cur.isConnected) cur.style.removeProperty('transition'); });
  } else {
    animerTrajectoireCurseur(cur, prevX, prevY, x, y, durMs, dist > 110 && !opts.vite && vitesseStudio !== 0 && !opts.durOverride);
    cur.classList.add('pret');
  }
  if (!opts.vite && vitesseStudio !== 0) {
    const waitMs = opts.durOverride > 0 ? durMs : (opts.cliquer ? Math.min(180, Math.round(durMs * 0.8)) : Math.min(95, Math.round(durMs * 0.4)));
    await pause(waitMs);
  }
  if (opts.cliquer) {
    cur.classList.add('clic');
    ondeClicTuile(refs, x, y);
    if (!opts.vite && vitesseStudio !== 0) await pause(vit(42, 24));
    cur.classList.remove('clic');
  }
}

async function ouvrirCheminTuileMulti(refs, st, chemin, lbl, mode, effet, vite) {
  if (!refs || !refs.treePane || !refs.treeList || !chemin || refs.treePane.offsetWidth <= 0) return null;
  let row = null;
  for (const el of refs.treeList.querySelectorAll('.f')) {
    if (el.title === chemin) { row = el; break; }
  }
  if (!row) return null;
  const closedDirs = [];
  for (let p = row.parentElement; p && p !== refs.treeList; p = p.parentElement) {
    if (p.tagName === 'DETAILS' && !p.open) closedDirs.unshift(p);
  }
  for (const d of closedDirs) {
    d.open = true;
    d.classList.add('ouvre-live');
    setTimeout(() => d.classList.remove('ouvre-live'), 420);
  }
  centrer(refs.treeList, row, !vite);
  if (effet) {
    row.classList.remove('lu', 'ecrit', 'neuf', 'parti');
    requestAnimationFrame(() => { if (row.isConnected) row.classList.add(effet); });
  }
  if (animerPeut(vite)) {
    await deplacerCurseurTuile(refs, st, row, lbl, { cliquer: true, mode, vite: false, ratioX: 0.35 });
  }
  return row;
}

async function animerTerminalTuileMulti(refs, st, e, vite) {
  if (!refs || !refs.termBody || !refs.termPane || refs.termPane.offsetHeight <= 0) return;
  const blocs = [...refs.termBody.querySelectorAll('.term-bloc:not(.en-cours)')];
  const bloc = blocs.at(-1);
  if (!bloc) return;
  const inv = bloc.querySelector('.invite');
  const sortieEl = bloc.querySelector('.term-sortie');
  if (animerPeut(vite)) {
    pulseElement(bloc, 'term-entree', 240);
    if (inv) {
      const fullCmd = '$ ' + (e.commande || '');
      const step = Math.max(2, Math.ceil(fullCmd.length / 16));
      for (let i = 1; i <= fullCmd.length; i += step) {
        if (!inv.isConnected || !vueMultiActive) break;
        inv.textContent = fullCmd.slice(0, i);
        await pause(vit(8, 4));
      }
      if (inv.isConnected) inv.textContent = fullCmd;
    }
    if (sortieEl && e.sortie) {
      const lines = String(e.sortie).replace(/\s+$/, '').split('\n');
      if (lines.length <= 24) {
        sortieEl.replaceChildren();
        const delay = Math.min(vit(14, 7), 180 / Math.max(1, lines.length));
        for (const l of lines) {
          if (!sortieEl.isConnected || !vueMultiActive) break;
          sortieEl.append(Object.assign(document.createElement('div'), { className: 'neuf', textContent: l }));
          refs.termBody.scrollTop = refs.termBody.scrollHeight;
          if (st.animQueue.length === 0) await pause(delay);
        }
      }
    }
    pulseElement(bloc, e.ok ? 'term-ok' : 'term-ko', 660);
  }
  refs.termBody.scrollTop = refs.termBody.scrollHeight;
}

async function animerCodeTuileMulti(refs, st, info, vite) {
  const code = refs.code;
  const token = ++st.codeRenderToken;
  const ext = (info.chemin.split('.').pop() || '').toLowerCase();
  const ops = Array.isArray(info.ops) ? info.ops : null;
  if (!ops || !ops.length || vite || !animerActif()) {
    rendreCodeTuileMulti(refs, st);
    return;
  }
  if (!info._intraDone) {
    enrichirOpsDiffIntra(ops);
    info._intraDone = true;
  }
  let startIdx = 0;
  if (ops.length > MULTI_LINES_MAX) {
    const firstChg = ops.findIndex(o => { const tp = opType(o); return tp === '+' || tp === '-'; });
    startIdx = firstChg >= 0 ? Math.max(0, firstChg - 12) : 0;
  }
  const slice = ops.slice(startIdx, startIdx + MULTI_LINES_MAX);
  const frag = document.createDocumentFragment();
  const retirees = [], ajouts = [];
  let premier = null;
  for (const o of slice) {
    const tp = opType(o);
    const d = document.createElement('div');
    if (tp === '…' || tp === 'saut') {
      d.className = 'l saut';
      d.textContent = t('ui.studio.skipped_lines', { count: o.saute ?? o.s ?? 0 });
    } else {
      const text = opText(o);
      d.className = 'l' + (tp === '+' ? ' plus' : tp === '-' ? ' moins' : '');
      d.dataset.n = tp === '-' ? '−' : (o.n || '');
      if (tp === '+') {
        d.classList.add('a-ecrire');
        ajouts.push({ o, text, el: d });
        if (!premier) premier = d;
      } else {
        d.innerHTML = htmlLigneDiff(o, ext, tp);
        if (tp === '-') {
          retirees.push(d);
          if (!premier) premier = d;
        }
      }
    }
    frag.append(d);
  }
  code.replaceChildren(refs.codePin, frag);
  if (premier && retirees.length) code.scrollTop = Math.max(0, premier.offsetTop - code.clientHeight * 0.28);

  const nomCourt = info.chemin.split('/').pop();
  const lbl = info.etat === 'n' ? t('ui.studio.cursor_create', { file: nomCourt }) : t('ui.studio.cursor_edit', { file: nomCourt });
  const qFactor = st.animQueue.length >= 5 ? 0.3 : st.animQueue.length >= 2 ? 0.62 : 1;
  const speedMult = vit(1, 0.48);

  if (retirees.length) {
    await deplacerCurseurTuile(refs, st, retirees[0], `${lbl} -${retirees.length}`, { mode: 'edit', vite: false, ratioX: 0.24, garderTape: true });
    if (st.codeRenderToken !== token) return;
    await pause(Math.max(30, Math.round(95 * qFactor * speedMult)));
    const effaceDur = Math.max(100, Math.round(220 * qFactor * speedMult));
    const stagger = retirees.length > 1 ? Math.min(18, Math.round(105 / retirees.length)) : 0;
    retirees.forEach((l, i) => {
      l.style.setProperty('--efface-dur', effaceDur + 'ms');
      l.style.setProperty('--efface-delay', (i * stagger) + 'ms');
      l.classList.add('efface');
    });
    await pause(effaceDur + (retirees.length - 1) * stagger + 24);
    retirees.forEach(l => l.remove());
  }

  if (!ajouts.length) return;
  const totalChars = ajouts.reduce((s, l) => s + l.text.length + 1, 0);
  const duree = Math.max(180, Math.min(950, (140 + totalChars * 2.4) * qFactor * speedMult));
  const charsPerMs = Math.max(0.08, totalChars / duree);
  const caret = Object.assign(document.createElement('span'), { className: 'curseur' });
  const animStart = performance.now();
  let lastTrack = 0;
  code.classList.add('en-frappe');
  if (refs.cursor) refs.cursor.classList.add('tape');
  if (refs.edProgress && refs.edProgressFill) {
    refs.root.dataset.animProgress = '1';
    refs.edProgress.hidden = false;
    refs.edProgressFill.style.transform = 'scaleX(0.05)';
  }
  try {
    for (let idx = 0; idx < ajouts.length; idx++) {
      if (refs.edProgressFill) {
        refs.edProgressFill.style.transform = `scaleX(${Math.min(1, (idx + 1) / ajouts.length).toFixed(2)})`;
      }
      const { o, text, el } = ajouts[idx];
      if (st.codeRenderToken !== token || !vueMultiActive) { caret.remove(); el.classList.remove('ligne-active'); return; }
      const htmlLigne = htmlLigneDiff(o, ext, '+');
      if (performance.now() - animStart > duree + 160 || st.animQueue.length >= RATTRAPAGE_MULTI) {
        const restant = ajouts.length - idx;
        const parFrame = Math.max(3, Math.ceil(restant / 3));
        for (let k = idx; k < ajouts.length; k += parFrame) {
          if (st.codeRenderToken !== token || !vueMultiActive) { caret.remove(); return; }
          const finLot = Math.min(ajouts.length, k + parFrame);
          for (let j = k; j < finLot; j++) {
            const it = ajouts[j];
            it.el.classList.remove('a-ecrire');
            it.el.innerHTML = htmlLigneDiff(it.o, ext, '+');
            it.el.classList.remove('ligne-active');
          }
          const dernierEl = ajouts[finLot - 1].el;
          pulseElement(dernierEl, 'ligne-ecrite', 460);
          centrer(code, dernierEl, false);
          if (finLot < ajouts.length) await new Promise(requestAnimationFrame);
        }
        break;
      }
      el.classList.remove('a-ecrire');
      el.classList.add('ligne-active');
      const stepper = preparerFrappeColoree(el, htmlLigne, caret);
      centrer(code, el, false);
      let needTrack = true;
      if (stepper.total > 0) {
        let pos = 0, lastFrame = performance.now();
        while (pos < stepper.total) {
          await new Promise(requestAnimationFrame);
          if (st.codeRenderToken !== token || !vueMultiActive) { caret.remove(); el.classList.remove('ligne-active'); return; }
          const now = performance.now();
          if (needTrack || now - lastTrack >= 110) {
            needTrack = false;
            lastTrack = now;
            deplacerCurseurTuile(refs, st, caret, `${lbl} :${o.n || ''}`, { mode: 'edit', vite: true, ratioX: 0.5, garderTape: true });
          }
          const dt = Math.min(64, Math.max(4, now - lastFrame));
          lastFrame = now;
          pos = Math.min(stepper.total, pos + Math.max(1, Math.round(charsPerMs * dt)));
          stepper.setPos(pos);
          if (now - animStart > duree + 180) { stepper.setPos(stepper.total); break; }
        }
      }
      stepper.finish();
      el.classList.remove('ligne-active');
      pulseElement(el, 'ligne-ecrite', 620);
    }
  } finally {
    code.classList.remove('en-frappe');
    caret.remove();
    if (refs.cursor) refs.cursor.classList.remove('tape');
    if (refs.root) delete refs.root.dataset.animProgress;
    if (refs.edProgress) refs.edProgress.hidden = true;
  }
}

// Name and state of the open file: said as soon as it opens, not after its animation.
function majEnteteCodeTuile(refs, info) {
  appliquerBadgeModeEditeur(refs.edBadge, info.etat);
  if (refs.edTitle) { refs.edTitle.textContent = info.chemin; refs.edTitle.title = info.chemin; }
  if (refs.bCopyPath) refs.bCopyPath.disabled = !info.chemin;
  if (refs.bOpenOs) refs.bOpenOs.disabled = !info.chemin || !info.existe;
  appliquerStatsDiffEl(refs.edStats, info.plus, info.moins, false);
}

async function jouerSceneTuileMulti(st) {
  if (st.animating) return;
  st.animating = true;
  let dernierMode = '';
  try {
    while (st.animQueue.length && vueMultiActive && ongletActuel === 'studio') {
      const e = st.animQueue.shift();
      const refs = multiTileEls.get(st.cle);
      if (!refs || !refs.root.isConnected) continue;
      const vite = !animerActif() || st.animQueue.length >= RATTRAPAGE_MULTI;

      if (e.type === 'ecrit') {
        dernierMode = 'edit';
        const info = st.files.get(e.chemin);
        if (!info) continue;
        if (st.followLive) st.selectedFile = e.chemin;
        const nomCourt = e.chemin.split('/').pop();
        const lbl = !info.existe ? t('ui.studio.cursor_delete', { file: nomCourt })
          : info.etat === 'n' ? t('ui.studio.cursor_create', { file: nomCourt })
          : t('ui.studio.cursor_edit', { file: nomCourt });
        st.dirtyTabs = true;
        st.dirtyCode = false;
        majTuileMulti(st, false, true);
        majEnteteCodeTuile(refs, info);
        if (!vite) {
          const flashCls = !info.existe ? 'tile-flash-delete'
            : e.outil === 'undo_change' ? 'tile-flash-undo'
            : e.outil === 'move_path' ? 'tile-flash-move'
            : info.etat === 'n' ? 'tile-flash-create' : '';
          if (flashCls) pulseElement(refs.root, flashCls, 850);
        }
        await ouvrirCheminTuileMulti(refs, st, e.chemin, lbl, 'edit', !info.existe ? 'parti' : (info.etat === 'n' ? 'neuf' : 'ecrit'), vite);
        const tabEl = [...refs.tabs.children].find(b => b.title === e.chemin);
        if (tabEl) await deplacerCurseurTuile(refs, st, tabEl, lbl, { cliquer: true, mode: 'edit', vite, ratioX: 0.45 });
        await animerCodeTuileMulti(refs, st, info, vite);
        if (info.plus || info.moins) setCurseurTuileMode(refs, 'edit', `+${info.plus}/-${info.moins}`, 'diff');
      } else if (e.type === 'lu') {
        // Fan-out parallel burst of consecutive reads in the same tile
        const burst = [e];
        while (burst.length < 10 && st.animQueue.length > 0 && st.animQueue[0].type === 'lu') {
          burst.push(st.animQueue.shift());
        }
        const dernierLu = burst[burst.length - 1];
        const modeLu = dernierLu.motif ? 'search' : 'read';
        dernierMode = 'read';
        if (burst.length >= 2 && !vite && refs.treePane && refs.treePane.offsetWidth > 0) {
          const fanNodes = [];
          for (const it of burst) {
            const rEl = await ouvrirCheminTuileMulti(refs, st, it.chemin, '', 'search', '', true);
            if (rEl) fanNodes.push(rEl);
          }
          fanNodes.forEach((el, idx) => setTimeout(() => pulseElement(el, 'arbre-fan-pulse', 620), idx * 28));
          if (fanNodes.length) {
            await deplacerCurseurTuile(refs, st, fanNodes[fanNodes.length - 1], t('ui.studio.burst_reads', { count: burst.length }), { cliquer: true, mode: 'search', vite: false, ratioX: 0.35 });
          }
        }
        const info = st.files.get(dernierLu.chemin);
        const nomCourt = dernierLu.chemin === '.' ? '.' : dernierLu.chemin.split('/').pop();
        const plage = dernierLu.debut ? `:${dernierLu.debut}${dernierLu.fin ? '-' + dernierLu.fin : '+'}` : '';
        const lbl = dernierLu.motif
          ? `${dernierLu.outil === 'find_files' ? '🧭' : '🔎'} ${dernierLu.motif}`
          : t('ui.studio.cursor_read', { file: `${nomCourt}${plage}` });
        if (burst.length === 1) {
          await ouvrirCheminTuileMulti(refs, st, dernierLu.chemin, lbl, modeLu, dernierLu.motif ? 'arbre-match-pulse' : 'lu', vite);
        }
        if (info) {
          if (st.followLive) st.selectedFile = dernierLu.chemin;
          st.dirtyTabs = true;
          st.dirtyCode = false;
          majTuileMulti(st, false);
          majEnteteCodeTuile(refs, info);
          const debutLu = Number(info.debut) || 0;
          const baseW = info.winDebut || 1;
          const needsFetch = info.existe && !info.raison && !info.erreur && (
            (!Array.isArray(info.lignesHtml) && info.apres === null) ||
            (Array.isArray(info.lignesHtml) && debutLu > 0 && (debutLu < baseW || debutLu > (baseW + info.lignesHtml.length - 1)))
          );
          if (needsFetch && !info._multiFetching) {
            info._multiFetching = true;
            const targetOffset = debutLu > 0 ? Math.max(1, debutLu - 20) : 1;
            const fetched = await chargerFenetreFichier(info, targetOffset, MULTI_LINES_MAX, st.port);
            info._multiFetching = false;
            if (fetched && fetched.ok && Array.isArray(fetched.lignesHtml)) {
              info.lignesHtml = fetched.lignesHtml;
              info.winDebut = fetched.debut || targetOffset;
              info.winFin = fetched.fin || (info.winDebut + info.lignesHtml.length - 1);
            }
          }
          const differeLecture = animerPeut(vite);
          rendreCodeTuileMulti(refs, st, { differeLecture, pourLecture: true });
          const tabEl = [...refs.tabs.children].find(b => b.title === dernierLu.chemin);
          if (tabEl) await deplacerCurseurTuile(refs, st, tabEl, lbl, { cliquer: true, mode: modeLu, vite, ratioX: 0.45 });
          const aLire = [...refs.code.querySelectorAll('.l[data-a-lire="1"]')];
          const lues = aLire.length ? aLire : [...refs.code.querySelectorAll('.l.ligne-lue')];
          const allL = [...refs.code.querySelectorAll('.l')];
          const lignes = lues.length ? lues.slice(0, 140) : allL.slice(0, 100);
          if (lignes.length && !vite) {
            const first = lignes[0];
            if (lignes.length === 1) {
              await deplacerCurseurTuile(refs, st, first, lbl, { mode: modeLu, vite: false, ratioX: 0.22 });
              if (first.dataset.aLire === '1') { delete first.dataset.aLire; first.classList.add('ligne-lue'); }
              first.classList.add('ligne-scan-lu');
              await pause(vit(75, 40));
              first.classList.remove('ligne-scan-lu');
              revelerLignesALire(refs.code);
            } else {
              await deplacerCurseurTuile(refs, st, first, lbl, { mode: modeLu, vite: false, ratioX: 0.22 });
              if (st.animQueue.length < 6 && vueMultiActive && first.isConnected) {
                const qFactor = st.animQueue.length >= 2 ? 0.5 : 1;
                const speedMult = vit(1, 0.52);
                if (refs.edProgress && refs.edProgressFill) {
                  refs.root.dataset.animProgress = '1';
                  refs.edProgress.hidden = false;
                  refs.edProgressFill.style.transform = 'scaleX(0.05)';
                }
                await animerDefilementLecture(refs.code, refs.code, lignes, {
                  speedMult,
                  qFactor,
                  revealRead: aLire.length > 0,
                  isCancelled: () => !vueMultiActive || ongletActuel !== 'studio' || st.animQueue.length >= RATTRAPAGE_MULTI,
                  onLine: (lineEl, idx, totalL) => {
                    if (refs.edProgressFill && totalL > 0) {
                      refs.edProgressFill.style.transform = `scaleX(${Math.min(1, (idx + 1) / totalL).toFixed(2)})`;
                    }
                    deplacerCurseurTuile(refs, st, lineEl, lbl, { mode: modeLu, vite: true, ratioX: 0.22 });
                  }
                });
                if (refs.root) delete refs.root.dataset.animProgress;
                if (refs.edProgress) refs.edProgress.hidden = true;
              } else {
                revelerLignesALire(refs.code);
              }
            }
          } else {
            revelerLignesALire(refs.code);
          }
        } else {
          await deplacerCurseurTuile(refs, st, refs.direct, lbl, { mode: modeLu, vite, ratioX: 0.35 });
        }
      } else if (e.type === 'cmd') {
        dernierMode = 'cmd';
        majTuileMulti(st, false, true);
        const target = (refs.termPane && refs.termPane.offsetHeight > 0) ? refs.termBody : refs.foot;
        await deplacerCurseurTuile(refs, st, target, `${t('ui.studio.cursor_cmd')} · ${(e.commande || '').slice(0, 24)}`, { mode: 'cmd', vite, ratioX: 0.25 });
        await animerTerminalTuileMulti(refs, st, e, vite);
        setCurseurTuileMode(refs, 'cmd', e.ok ? '✓' : '✗', e.ok ? 'ok' : 'ko');
        if (!vite) pulseElement(refs.foot, e.ok ? 'term-ok' : 'term-ko', 660);
      } else if (e.type === 'ext' || e.type === 'web' || e.type === 'meta') {
        dernierMode = e.type === 'web' ? 'search' : 'nav';
        majTuileMulti(st, false, true);
        const cible = e.cible || e.url || e.outil || e.type;
        const flashCls = e.type === 'ext' ? 'tile-flash-ext' : e.type === 'web' ? 'tile-flash-web' : 'tile-flash-meta';
        if (!vite) pulseElement(refs.root, flashCls, 820);
        const target = (refs.sidePane && refs.sidePane.offsetWidth > 0) ? refs.sideFeed : refs.direct;
        await deplacerCurseurTuile(refs, st, target, String(cible).slice(0, 28), { cliquer: true, mode: dernierMode, vite, ratioX: 0.3 });
        setCurseurTuileMode(refs, dernierMode, e.ok === false ? '✗' : '✓', e.ok === false ? 'ko' : 'ok');
      }
    }
  } finally {
    st.animating = false;
    const refs = multiTileEls.get(st.cle);
    if (refs && refs.root.isConnected) {
      if ((st.dirtyTree || st.dirtyTabs || st.dirtyCode) && vueMultiActive && ongletActuel === 'studio') {
        majTuileMulti(st, false);
      }
      programmerReposCurseurTuile(refs, st, dernierMode);
    }
  }
}

function ouvrirFichierTuileMulti(st, chemin) {
  if (!st || !chemin) return;
  let info = st.files.get(chemin);
  if (!info) {
    info = {
      chemin, outil: 'read_file',
      avant: null, apres: null, ops: null, lignesHtml: null,
      winDebut: 0, winFin: 0,
      existe: true, erreur: '', raison: '', changeId: 0, plus: 0, moins: 0,
      debut: 0, fin: 0, etat: 'r'
    };
    st.files.set(chemin, info);
    const idx = st.tabOrder.indexOf(chemin);
    if (idx !== -1) st.tabOrder.splice(idx, 1);
    st.tabOrder.unshift(chemin);
    if (st.tabOrder.length > MULTI_FILES_MAX) {
      const drop = st.tabOrder.pop();
      if (drop !== chemin) st.files.delete(drop);
    }
  }
  st.dirtyTree = true;
  montrerFichierTuile(st, chemin);
}
// The clicked file is shown even while the timeline is parked on a past step.
function montrerFichierTuile(st, chemin) {
  st.codeRenderToken++;
  st.selectedFile = chemin;
  st.followLive = st.tabOrder[0] === chemin;
  st.dirtyTabs = true;
  st.dirtyCode = true;
  majTuileMulti(st);
  const refs = multiTileEls.get(st.cle);
  if (refs && st.dirtyCode && !multiLiveFollow && !st.animating) {
    st.dirtyCode = false;
    rendreCodeTuileMulti(refs, st);
  }
}

function appliquerPanneauxTuileMulti(refs, st) {
  if (!refs || !st) return;
  const setMode = (key, globalOn) => {
    const ov = st.panes[key];
    const pin = ov === true;
    const off = ov === false || (ov === null && !globalOn);
    const auto = ov === null && globalOn;
    refs.root.classList.toggle(`tile-${key}-pin`, pin);
    refs.root.classList.toggle(`tile-${key}-off`, off);
    refs.root.classList.toggle(`tile-${key}-auto`, auto);
    return pin || auto;
  };
  const treeOn = setMode('tree', voirArbre);
  const termOn = setMode('term', voirTerminal);
  const inspOn = setMode('insp', voirFil);
  if (refs.bTree) refs.bTree.setAttribute('aria-pressed', String(treeOn));
  if (refs.bTerm) refs.bTerm.setAttribute('aria-pressed', String(termOn));
  if (refs.bInsp) refs.bInsp.setAttribute('aria-pressed', String(inspOn));
  for (const b of refs.inspTabs) {
    b.setAttribute('aria-selected', String(b.dataset.multiInsp === st.inspTab));
  }
  for (const p of refs.inspPanes) {
    p.hidden = p.dataset.multiInspPane !== st.inspTab;
  }
}

function chargerApercuTuileMulti(refs, st, flash = false) {
  if (!refs || !st) return;
  if (st.apercuCapture && st.apercuCapture.name) {
    const capUrl = `./api/scene-capture?name=${encodeURIComponent(st.apercuCapture.name)}&port=${encodeURIComponent(st.port)}`;
    refs.apercuNom.textContent = st.apercuCapture.label || st.apercuCapture.name;
    refs.inspDotApercu.hidden = false;
    refs.apercuEmpty.hidden = true;
    refs.apercuFrame.hidden = true;
    if (refs.apercuCapWrap && refs.apercuCapImg) {
      refs.apercuCapWrap.hidden = false;
      chargerCapture(refs.apercuCapImg, capUrl, { lien: refs.apercuOpen, frais: flash });
      if (flash) {
        pulseElement(refs.apercuCapImg, 'maj', 1400);
        if (refs.inspTabs && refs.inspTabs[0]) pulseElement(refs.inspTabs[0], 'apercu-pulse', 980);
      }
    }
    return;
  }
  if (refs.apercuCapWrap) refs.apercuCapWrap.hidden = true;
  if (!st.apercuBase || !st.apercuPage) return;
  const url = st.apercuBase + st.apercuPage.split('/').map(encodeURIComponent).join('/');
  refs.apercuNom.textContent = st.apercuPage;
  refs.apercuOpen.href = url;
  refs.apercuOpen.hidden = false;
  refs.inspDotApercu.hidden = false;
  refs.apercuEmpty.hidden = true;
  refs.apercuFrame.hidden = false;
  if (refs.apercuStatut) {
    refs.apercuStatut.hidden = false;
    refs.apercuStatut.textContent = new Date().toLocaleTimeString().slice(0, 8);
  }
  const bustUrl = url + (url.includes('?') ? '&' : '?') + '_t=' + Date.now();
  st.apercuLoadedUrl = url;
  refs.apercuFrame.src = bustUrl;
  if (flash) {
    pulseElement(refs.apercuFrame, 'maj', 1400);
    if (refs.inspTabs && refs.inspTabs[0]) pulseElement(refs.inspTabs[0], 'apercu-pulse', 980);
  }
}

function rendreArbreTuileMulti(refs, st) {
  const list = Array.isArray(st.tree) ? st.tree : [];
  const q = (st.treeFilter || '').trim().toLowerCase();
  const onlyMod = !!st.treeModifiedOnly;
  refs.treeCount.textContent = t('ui.studio.files_count', { count: list.length });
  refs.treeAllBtn.setAttribute('aria-pressed', String(!onlyMod));
  refs.treeModBtn.setAttribute('aria-pressed', String(onlyMod));

  const filtered = list.filter(ch => {
    if (q && !ch.toLowerCase().includes(q)) return false;
    if (onlyMod && !st.files.has(ch)) return false;
    return true;
  });

  if (!filtered.length) {
    refs.treeList.replaceChildren(Object.assign(document.createElement('div'), {
      className: 'multi-tree-empty',
      textContent: list.length ? t('ui.settings.no_match') : t('ui.studio.multi_waiting')
    }));
    return;
  }

  const rootNode = { el: document.createDocumentFragment(), enfants: new Map() };
  const sorted = [...filtered].sort((a, b) => a.localeCompare(b));
  for (const ch of sorted) {
    const parts = ch.split('/');
    let cur = rootNode;
    for (const [i, dir] of parts.slice(0, -1).entries()) {
      if (!cur.enfants.has(dir)) {
        const d = document.createElement('details'), chemin = parts.slice(0, i + 1).join('/');
        const filtre = !!(q || onlyMod);
        d.open = filtre || (st.dossiersOuverts?.get(chemin) ?? parts.length <= 2);
        const titre = Object.assign(document.createElement('summary'), { textContent: '📁 ' + dir });
        if (!filtre) titre.addEventListener('click', () => (st.dossiersOuverts ??= new Map()).set(chemin, !d.open));   // kept across redraws
        d.append(titre);
        cur.el.append(d);
        cur.enfants.set(dir, { el: d, enfants: new Map() });
      }
      cur = cur.enfants.get(dir);
    }
    const name = parts.at(-1);
    const row = Object.assign(document.createElement('div'), { className: 'f cliquable', title: ch });
    const info = st.files.get(ch);
    if (info) row.classList.add('touche-' + info.etat);
    if (st.selectedFile === ch) row.classList.add('courant');
    const ext = name.split('.').pop().toLowerCase();
    const dot = Object.assign(document.createElement('span'), { className: 'f-ext' });
    if (EXT_COULEURS[ext]) dot.style.background = EXT_COULEURS[ext];
    const nomS = Object.assign(document.createElement('span'), { className: 'f-nom', textContent: name });
    const badge = Object.assign(document.createElement('span'), { className: 'f-badge' });
    if (info) badge.textContent = info.etat === 'n' ? '+' : info.etat === 'd' ? 'D' : info.etat === 'r' ? '👁' : 'M';
    row.append(dot, nomS, badge);
    row.addEventListener('click', () => ouvrirFichierTuileMulti(st, ch));
    cur.el.append(row);
  }
  refs.treeList.replaceChildren(rootNode.el);
}

// Changes, not files: one file changed three times is three undos. The server lists the latest ones only;
// `changementsActifs` is the full count when it sends it.
function nbChangementsActifs(m) {
  if (m && Number.isFinite(m.changementsActifs)) return m.changementsActifs;
  return ((m && m.changements) || []).filter(c => !c.annule).length;
}
function rendreChangementsTuileMulti(refs, st) {
  const mods = [...st.files.values()].filter(f => f.etat !== 'r').sort(parRecence);
  refs.inspChgCount.textContent = String(mods.length);
  if (!mods.length) {
    refs.chgList.replaceChildren(Object.assign(document.createElement('div'), {
      className: 'multi-tree-empty',
      textContent: t('ui.studio.changes_empty')
    }));
    return;
  }
  refs.chgList.replaceChildren(...mods.map(info => {
    const row = Object.assign(document.createElement('div'), { className: 'chg-item', title: [info.chemin, info.outil].filter(Boolean).join(' · ') });
    const left = Object.assign(document.createElement('div'), { className: 'chg-item-info' });
    left.append(Object.assign(document.createElement('span'), { className: 'chg-item-nom', textContent: info.chemin.split('/').pop() }));
    const meta = Object.assign(document.createElement('div'), { className: 'chg-item-meta' });
    const stats = (info.plus || info.moins) ? `<span class="diff-plus">+${info.plus}</span><span class="diff-moins">−${info.moins}</span>` : '';
    meta.innerHTML = `${stats}<span class="chg-item-dir">${echappeHtml(dossierDe(info.chemin))}</span>`;
    left.append(meta);
    row.append(left);
    if (info.changeId) {
      const b = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.studio.undo_file') });
      b.addEventListener('click', ev => {
        ev.stopPropagation();
        confirmerAction(t('ui.confirm.undo_file', { path: info.chemin }), () => avecChargement(b, async () => {
          const r = await api('mcp-annuler', { id: info.changeId, port: st.port }).catch(err => ({ ok: false, message: err.message }));
          toast(r.message, !r.ok);
          sonderMultiMaintenant();
        }));
      });
      row.append(b);
    }
    row.addEventListener('click', () => ouvrirFichierTuileMulti(st, info.chemin));
    return row;
  }));
}

function synchroniserTerminalTuileMulti(refs, st) {
  const enCours = (st.mcp && Array.isArray(st.mcp.enCours)) ? st.mcp.enCours : [];
  const liveCmds = enCours.filter(a => /^(execute_command|start_job|run_task)$/.test(a.outil));
  const last = st.cmds.at(-1);
  const nextDotCls = 'term-dot' + (liveCmds.length ? ' run' : last ? (last.ok ? ' ok' : ' ko') : '');
  if (refs.termDot.className !== nextDotCls) refs.termDot.className = nextDotCls;
  if (refs.termRunPill) {
    refs.termRunPill.hidden = liveCmds.length === 0;
    if (liveCmds.length > 0) refs.termRunPill.textContent = t('ui.studio.term_running', { count: liveCmds.length });
  }

  const activeKeys = new Map();
  for (const a of liveCmds) {
    const k = `p:${st.cle}:${cleAppelActif(a)}`;
    activeKeys.set(k, a);
    debutAppelMs(a, k);
  }
  const existingLive = new Map();
  for (const el of [...refs.termBody.querySelectorAll('.term-bloc.en-cours[data-live-cmd-key]')]) {
    const k = el.dataset.liveCmdKey || '';
    if (!k || !activeKeys.has(k)) el.remove();
    else existingLive.set(k, el);
  }
  let added = false;
  for (const [k, a] of activeKeys) {
    if (existingLive.has(k)) continue;
    const t0 = debutAppelMs(a, k);
    const bloc = Object.assign(document.createElement('div'), { className: 'term-bloc en-cours' });
    bloc.dataset.liveCmdKey = k;
    const ent = Object.assign(document.createElement('div'), { className: 'term-entete' });
    ent.append(
      Object.assign(document.createElement('span'), { className: 'invite', textContent: '$ ' + (a.cible || a.outil) }),
      Object.assign(document.createElement('span'), { className: 'term-badge run', textContent: t('ui.studio.term_badge_running') }),
      Object.assign(document.createElement('span'), { className: 'term-chrono', textContent: formaterChronoActif(t0) })
    );
    bloc.append(ent);
    refs.termBody.append(bloc);
    added = true;
  }
  if (added) refs.termBody.scrollTop = refs.termBody.scrollHeight;
}

function rendreTerminalTuileMulti(refs, st) {
  refs.termCount.textContent = st.cmds.length ? t('ui.studio.cmd_count', { count: st.cmds.length }) : '';
  // Preserve live running command blocks across finished-history rebuilds so their CSS animation never resets
  const liveNodes = [...refs.termBody.querySelectorAll('.term-bloc.en-cours[data-live-cmd-key]')];
  const frag = document.createDocumentFragment();
  for (const c of st.cmds) {
    if (st.termErrorsOnly && c.ok) continue;
    const bloc = Object.assign(document.createElement('div'), { className: 'term-bloc' });
    const ent = Object.assign(document.createElement('div'), { className: 'term-entete' });
    const inv = Object.assign(document.createElement('span'), { className: 'invite' + (c.ok ? '' : ' rate'), textContent: '$ ' + c.commande });
    const hr = Object.assign(document.createElement('span'), { className: 'term-heure', textContent: c.time || '' });
    const bd = Object.assign(document.createElement('span'), { className: 'term-badge ' + (c.ok ? 'ok' : 'ko'), textContent: c.ok ? 'OK' : 'ERR' });
    ent.append(inv, hr, bd);
    bloc.append(ent);
    if (c.sortie) {
      bloc.append(Object.assign(document.createElement('div'), { className: 'term-sortie', textContent: c.sortie }));
    }
    frag.append(bloc);
  }
  for (const live of liveNodes) frag.append(live);
  refs.termBody.dataset.vide = t('ui.studio.terminal_empty');
  refs.termBody.replaceChildren(frag);
  synchroniserTerminalTuileMulti(refs, st);
  refs.termBody.scrollTop = refs.termBody.scrollHeight;
}

function creerTuileMulti(st) {
  const projKey = cleProjetMulti(st);
  const root = document.createElement('article');
  root.className = 'multi-tile';
  root.dataset.port = String(st.port);
  if (st.agent) {
    root.dataset.agent = st.agent.cle;
    root.style.setProperty('--sess-c', couleurAgent(st.agent.sessions[0].id));
  }
  root.dataset.projKey = projKey;
  root.addEventListener('click', () => {
    if (vueMultiActive && cleCibleMulti() !== st.cle) selectionnerCibleSeanceMulti(st.cle);
  });

  const head = document.createElement('div');
  head.className = 'multi-tile-head';
  head.draggable = true;
  head.addEventListener('dblclick', () => focusProjetDepuisMulti(st.port, filtreSoloDe(st)));
  head.addEventListener('dragstart', ev => {
    multiDragKey = root.dataset.projKey || projKey;
    root.classList.add('dragging');
    try { ev.dataTransfer.effectAllowed = 'move'; ev.dataTransfer.setData('text/plain', multiDragKey); } catch {}
  });
  head.addEventListener('dragend', () => {
    multiDragKey = '';
    root.classList.remove('dragging');
    for (const el of document.querySelectorAll('.multi-tile.drag-over')) el.classList.remove('drag-over');
  });
  root.addEventListener('dragover', ev => {
    if (!multiDragKey || multiDragKey === (root.dataset.projKey || projKey)) return;
    ev.preventDefault();
    root.classList.add('drag-over');
  });
  root.addEventListener('dragleave', () => root.classList.remove('drag-over'));
  root.addEventListener('drop', ev => {
    if (!multiDragKey) return;
    ev.preventDefault();
    root.classList.remove('drag-over');
    reordonnerTuilesMulti(multiDragKey, root.dataset.projKey || projKey);
    multiDragKey = '';
  });

  const ident = document.createElement('div');
  ident.className = 'multi-tile-ident';
  const dragGrip = Object.assign(document.createElement('span'), {
    className: 'multi-drag-grip',
    textContent: '⠿',
    title: t('ui.studio.multi_drag_hint')
  });
  const dot = document.createElement('span');
  dot.className = 'multi-tile-dot ok';
  const ico = creerIconeProjet(st.dossier, 'multi-tile-proj-ico', 16);
  const sbBadge = document.createElement('span');
  sbBadge.className = 'multi-tile-sb';
  sbBadge.textContent = '🛡';
  sbBadge.hidden = !st.sandbox;
  sbBadge.setAttribute('aria-hidden', 'true');
  const nom = document.createElement('strong');
  nom.className = 'multi-tile-nom';
  const portEl = document.createElement('span');
  portEl.className = 'multi-tile-port';
  portEl.textContent = st.agent ? nomDossier(st.dossier) : ':' + st.port;
  portEl.classList.toggle('dossier', !!st.agent);
  const ou = Object.assign(document.createElement('span'), { className: 'multi-tile-port dossier multi-tile-ou', hidden: true });
  ident.append(dragGrip, dot, ico, sbBadge, nom, portEl, ou);

  const status = document.createElement('span');
  status.className = 'multi-tile-status';
  status.hidden = true;
  const tilePlan = Object.assign(document.createElement('button'), {
    type: 'button',
    className: 'multi-tile-plan',
    hidden: true
  });
  tilePlan.setAttribute('aria-expanded', 'false');
  const tilePlanTxt = document.createElement('span');
  const tilePlanTrack = Object.assign(document.createElement('span'), { className: 'mini-progress-track' });
  const tilePlanFill = Object.assign(document.createElement('span'), { className: 'mini-progress-fill' });
  tilePlanTrack.append(tilePlanFill);
  tilePlan.append(tilePlanTxt, tilePlanTrack);
  const tilePlanPop = Object.assign(document.createElement('div'), { className: 'multi-tile-plan-pop', hidden: true });
  tilePlan.addEventListener('click', ev => {
    ev.stopPropagation();
    const open = tilePlanPop.hidden;
    fermerPlansTuilesMulti(open ? st.cle : 0);
    tilePlanPop.hidden = !open;
    tilePlan.setAttribute('aria-expanded', String(open));
    if (vueMultiActive && cleCibleMulti() !== st.cle) selectionnerCibleSeanceMulti(st.cle);
  });

  const paneBtns = document.createElement('div');
  paneBtns.className = 'multi-tile-panes';
  const mkPaneToggle = (key, icon, titleKey, globalGetter) => {
    const b = Object.assign(document.createElement('button'), {
      type: 'button',
      className: 'mini-btn mini-ico multi-pane-btn',
      textContent: icon,
      title: t(titleKey)
    });
    b.addEventListener('click', ev => {
      ev.stopPropagation();
      const cur = multiStates.get(st.cle);
      const r = multiTileEls.get(st.cle);
      if (!cur || !r) return;
      const paneEl = key === 'tree' ? r.treePane : key === 'term' ? r.termPane : r.sidePane;
      const currentlyShown = paneEl && paneEl.offsetWidth > 0 && paneEl.offsetHeight > 0;
      cur.panes[key] = !currentlyShown;
      appliquerPanneauxTuileMulti(r, cur);
      if (key === 'tree' && cur.panes.tree && !cur.treeLoaded) sonderMultiMaintenant();
    });
    return b;
  };
  const bTree = mkPaneToggle('tree', '📁', 'ui.studio.toggle_tree', () => voirArbre);
  const bTerm = mkPaneToggle('term', '⌨', 'ui.studio.toggle_terminal', () => voirTerminal);
  const bInsp = mkPaneToggle('insp', '✦', 'ui.studio.toggle_inspector', () => voirFil);
  paneBtns.append(bTree, bTerm, bInsp);

  const acts = document.createElement('div');
  acts.className = 'multi-tile-acts';
  const bCopy = Object.assign(document.createElement('button'), {
    type: 'button',
    className: 'mini-btn mini-ico',
    textContent: '🔗',
    title: t('ui.studio.multi_copy_link')
  });
  bCopy.addEventListener('click', ev => {
    ev.stopPropagation();
    const cur = multiStates.get(st.cle);
    const url = cur && cur.mcp && cur.mcp.lien ? String(cur.mcp.lien) : '';
    avecChargement(bCopy, async () => {
      const r = await api('action', { nom: 'lien', port: st.port }).catch(e => ({ ok: false, message: e.message }));
      if (url && navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(url).catch(() => {});
      }
      if (r.ok) animerCopie(bCopy);
      toast(r.ok ? t('ui.session.link_copied_proj', { folder: nomDossier(cur ? cur.dossier : st.dossier) }) : r.message, !r.ok);
    });
  });
  const bControls = Object.assign(document.createElement('button'), {
    type: 'button',
    className: 'mini-btn mini-ico multi-controls-btn',
    title: t('ui.studio.multi_controls_btn_title', { folder: nomDossier(st.dossier) })
  });
  bControls.innerHTML = '<svg class="ui-ico" viewBox="0 0 16 16" aria-hidden="true"><path d="M9.1 1.4 2.6 9h4.6l-.3 5.6L13.4 7H8.8l.3-5.6z"/></svg>';
  bControls.addEventListener('click', ev => {
    ev.stopPropagation();
    selectionnerCibleSeanceMulti(st.cle, { openDrawer: true });
  });
  const bZoom = Object.assign(document.createElement('button'), {
    type: 'button',
    className: 'mini-btn mini-ico multi-zoom-btn',
    title: t('ui.studio.multi_zoom_title')
  });
  bZoom.setAttribute('aria-pressed', 'false');
  bZoom.innerHTML = '<svg class="ui-ico" viewBox="0 0 16 16" aria-hidden="true"><path d="M2.5 6V2.5H6M10 2.5h3.5V6M13.5 10v3.5H10M6 13.5H2.5V10"/></svg>';
  bZoom.addEventListener('click', ev => {
    ev.stopPropagation();
    basculerZoomTuileMulti(st.cle);
  });
  const bFocus = Object.assign(document.createElement('button'), {
    type: 'button',
    className: 'mini-btn principal multi-focus-btn',
    textContent: '↗ ' + t('ui.studio.multi_focus'),
    title: t('ui.studio.multi_focus_title')
  });
  bFocus.addEventListener('click', ev => {
    ev.stopPropagation();
    focusProjetDepuisMulti(st.port, filtreSoloDe(st));
  });
  const headMore = creerMenuOverflow('multi-head', [paneBtns, bCopy]);
  acts.append(headMore, bControls, bZoom, bFocus);
  head.append(ident, status, tilePlan, acts);

  const accessBox = document.createElement('div');
  accessBox.className = 'multi-tile-access';
  accessBox.hidden = true;

  const direct = document.createElement('div');
  direct.className = 'multi-tile-direct';
  direct.dataset.vide = t('ui.studio.waiting');

  // Solo-parity upper workspace: File Tree | Editor | 3-Tab Inspector
  const body = document.createElement('div');
  body.className = 'multi-tile-body';

  // 1. Per-project File Tree
  const treePane = document.createElement('aside');
  treePane.className = 'multi-tile-tree';
  const treeHead = document.createElement('div');
  treeHead.className = 'multi-tree-head';
  const treeFilter = Object.assign(document.createElement('input'), {
    type: 'search',
    className: 'multi-tree-filter',
    placeholder: t('ui.studio.filter_files'),
    autocomplete: 'off'
  });
  treeFilter.addEventListener('input', () => {
    const cur = multiStates.get(st.cle);
    const r = multiTileEls.get(st.cle);
    if (!cur || !r) return;
    cur.treeFilter = treeFilter.value || '';
    rendreArbreTuileMulti(r, cur);
  });
  const treeMeta = document.createElement('div');
  treeMeta.className = 'multi-tree-meta';
  const treeCount = Object.assign(document.createElement('span'), { className: 'compte-pill' });
  const treeSeg = Object.assign(document.createElement('div'), { className: 'seg-group' });
  const treeAllBtn = Object.assign(document.createElement('button'), {
    type: 'button', className: 'mini-btn seg-btn', textContent: t('ui.studio.tree_all')
  });
  const treeModBtn = Object.assign(document.createElement('button'), {
    type: 'button', className: 'mini-btn seg-btn', textContent: t('ui.studio.only_touched')
  });
  treeAllBtn.addEventListener('click', () => {
    const cur = multiStates.get(st.cle), r = multiTileEls.get(st.cle);
    if (!cur || !r) return;
    cur.treeModifiedOnly = false;
    rendreArbreTuileMulti(r, cur);
  });
  treeModBtn.addEventListener('click', () => {
    const cur = multiStates.get(st.cle), r = multiTileEls.get(st.cle);
    if (!cur || !r) return;
    cur.treeModifiedOnly = true;
    rendreArbreTuileMulti(r, cur);
  });
  const treeExpActs = Object.assign(document.createElement('div'), { className: 'mini-actions' });
  const bTreeExp = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn mini-ico', textContent: '+', title: t('ui.studio.expand_all') });
  const bTreeCol = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn mini-ico', textContent: '-', title: t('ui.studio.collapse_all') });
  bTreeExp.addEventListener('click', () => { for (const d of treeList.querySelectorAll('details')) d.open = true; });
  bTreeCol.addEventListener('click', () => { for (const d of treeList.querySelectorAll('details')) d.open = false; });
  treeExpActs.append(bTreeExp, bTreeCol);
  treeSeg.append(treeAllBtn, treeModBtn);
  treeMeta.append(treeCount, treeSeg, treeExpActs);
  treeHead.append(treeFilter, treeMeta);
  const treeList = document.createElement('div');
  treeList.className = 'multi-tree-list arbre';
  treePane.append(treeHead, treeList);

  // 2. Per-project Editor (tabs + compact toolbar + code/diff)
  const mainPane = document.createElement('div');
  mainPane.className = 'multi-tile-main';
  const tabs = document.createElement('div');
  tabs.className = 'multi-tile-tabs';
  tabs.setAttribute('role', 'tablist');

  const edBar = document.createElement('div');
  edBar.className = 'multi-ed-bar';
  const edProgress = Object.assign(document.createElement('div'), { className: 'multi-ed-progress', hidden: true });
  const edProgressFill = document.createElement('span');
  edProgress.append(edProgressFill);
  const edTitleWrap = document.createElement('div');
  edTitleWrap.className = 'multi-ed-title-wrap';
  const edBadge = Object.assign(document.createElement('span'), { className: 'ed-mode-badge', hidden: true });
  const edTitle = Object.assign(document.createElement('span'), {
    className: 'multi-ed-title',
    textContent: t('ui.studio.editor_idle')
  });
  const edStats = Object.assign(document.createElement('span'), { className: 'diff-stats', hidden: true });
  edTitleWrap.append(edBadge, edTitle, edStats);

  const edTools = document.createElement('div');
  edTools.className = 'mini-actions multi-ed-tools';
  const bPrevHunk = Object.assign(document.createElement('button'), {
    type: 'button', className: 'mini-btn mini-ico', disabled: true, textContent: '↑', title: t('ui.studio.prev_change')
  });
  const bNextHunk = Object.assign(document.createElement('button'), {
    type: 'button', className: 'mini-btn mini-ico', disabled: true, textContent: '↓', title: t('ui.studio.next_change')
  });
  const allerHunkTuileMulti = delta => {
    const hunks = collecterHunksEditeur(code);
    if (!hunks.length) return;
    const rawIdx = Number(code.dataset.hunkIdx);
    const curIdx = Number.isFinite(rawIdx) ? rawIdx : -1;
    const nextIdx = curIdx < 0
      ? (delta < 0 ? hunks.length - 1 : 0)
      : (curIdx + delta + hunks.length) % hunks.length;
    code.dataset.hunkIdx = String(nextIdx);
    centrer(code, hunks[nextIdx]);
  };
  bPrevHunk.addEventListener('click', () => allerHunkTuileMulti(-1));
  bNextHunk.addEventListener('click', () => allerHunkTuileMulti(1));

  const modeSeg = Object.assign(document.createElement('div'), { className: 'seg-group' });
  const bDiff = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn seg-btn', textContent: t('ui.studio.view_diff') });
  const bCode = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn seg-btn', textContent: t('ui.studio.view_code') });
  bDiff.addEventListener('click', () => {
    const cur = multiStates.get(st.cle), r = multiTileEls.get(st.cle);
    if (!cur || !r) return;
    cur.editorMode = 'diff';
    rendreCodeTuileMulti(r, cur);
  });
  bCode.addEventListener('click', () => {
    const cur = multiStates.get(st.cle), r = multiTileEls.get(st.cle);
    if (!cur || !r) return;
    cur.editorMode = 'code';
    rendreCodeTuileMulti(r, cur);
  });
  modeSeg.append(bDiff, bCode);

  const bUndo = Object.assign(document.createElement('button'), {
    type: 'button', className: 'mini-btn', hidden: true, textContent: t('ui.studio.undo_file'), title: t('ui.studio.undo_file_title')
  });
  bUndo.addEventListener('click', () => {
    const cur = multiStates.get(st.cle);
    const info = cur && cur.selectedFile ? cur.files.get(cur.selectedFile) : null;
    if (!info || !info.changeId) return;
    confirmerAction(t('ui.confirm.undo_file', { path: info.chemin || cur.selectedFile }), () => avecChargement(bUndo, async () => {
      const r = await api('mcp-annuler', { id: info.changeId, port: st.port }).catch(err => ({ ok: false, message: err.message }));
      toast(r.message, !r.ok);
      sonderMultiMaintenant();
    }));
  });
  const bCopyPath = Object.assign(document.createElement('button'), {
    type: 'button', className: 'mini-btn mini-ico', disabled: true, textContent: '📋', title: t('ui.studio.copy_path_title')
  });
  bCopyPath.addEventListener('click', async () => {
    const cur = multiStates.get(st.cle);
    if (!cur || !cur.selectedFile) return;
    try {
      await navigator.clipboard.writeText(cur.selectedFile);
      toast(t('ui.studio.path_copied', { path: cur.selectedFile }));
    } catch { toast(t('ui.studio.copy_failed'), true); }
  });
  const bOpenOs = Object.assign(document.createElement('button'), {
    type: 'button', className: 'mini-btn mini-ico', disabled: true, textContent: '↗', title: t('ui.studio.open_in_editor_title')
  });
  bOpenOs.addEventListener('click', () => {
    const cur = multiStates.get(st.cle);
    if (!cur || !cur.selectedFile) return;
    avecChargement(bOpenOs, async () => {
      const r = await api('action', { nom: 'ouvrir-fichier', chemin: cur.selectedFile, port: st.port }).catch(e => ({ ok: false, message: e.message }));
      toast(r.message, !r.ok);
    });
  });
  const bCopyCode = Object.assign(document.createElement('button'), {
    type: 'button', className: 'mini-btn', disabled: true, textContent: t('ui.studio.copy_code')
  });
  bCopyCode.addEventListener('click', async () => {
    const cur = multiStates.get(st.cle);
    const info = cur && cur.selectedFile ? cur.files.get(cur.selectedFile) : null;
    if (!info) return;
    let txt = info.apres ?? info.avant ?? null;
    if (txt === null && info.existe) {
      const r = await api(`scene-file?path=${encodeURIComponent(info.chemin)}&raw=1&port=${encodeURIComponent(st.port)}`).catch(() => null);
      if (r && r.ok && typeof r.texte === 'string') txt = r.texte;
    }
    if (txt !== null) copierTexte(txt);
    else toast(t('ui.studio.copy_failed'), true);
  });
  const bFollow = Object.assign(document.createElement('button'), {
    type: 'button', className: 'mini-btn btn-suivre', textContent: t('ui.studio.follow_live'), title: t('ui.studio.follow_live_title')
  });
  bFollow.addEventListener('click', () => {
    const cur = multiStates.get(st.cle), r = multiTileEls.get(st.cle);
    if (!cur || !r) return;
    cur.followLive = !cur.followLive;
    if (cur.followLive && cur.tabOrder.length && cur.selectedFile !== cur.tabOrder[0]) {
      cur.selectedFile = cur.tabOrder[0];
      cur.dirtyTabs = true;
      cur.dirtyCode = true;
      majTuileMulti(cur);
    } else {
      bFollow.setAttribute('aria-pressed', String(cur.followLive));
      bFollow.textContent = cur.followLive ? t('ui.studio.follow_live') : t('ui.studio.paused_live');
    }
  });
  const bFind = Object.assign(document.createElement('button'), {
    type: 'button', className: 'mini-btn mini-ico', textContent: '🔎', title: t('ui.studio.find_title')
  });
  const edFindBar = Object.assign(document.createElement('div'), { className: 'multi-ed-find', hidden: true });
  const edFindInput = Object.assign(document.createElement('input'), {
    type: 'search', placeholder: t('ui.studio.find_placeholder'), autocomplete: 'off'
  });
  const edFindCount = Object.assign(document.createElement('span'), { className: 'doux ed-recherche-compte', textContent: '0/0' });
  const bFindPrev = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn mini-ico', textContent: '↑', title: t('ui.studio.find_prev_title') });
  const bFindNext = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn mini-ico', textContent: '↓', title: t('ui.studio.find_next_title') });
  const bFindClose = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn mini-ico', textContent: '✕', title: t('ui.studio.find_close_title') });
  edFindBar.append(edFindInput, edFindCount, bFindPrev, bFindNext, bFindClose);
  let tileFindHits = [], tileFindIdx = -1;
  const runTileFind = (jumpDelta = 0) => {
    for (const el of code.querySelectorAll('.find-match, .find-match-cur')) el.classList.remove('find-match', 'find-match-cur');
    const q = (edFindInput.value || '').trim().toLowerCase();
    tileFindHits = [];
    if (q) {
      for (const el of code.querySelectorAll('.l')) {
        if ((el.textContent || '').toLowerCase().includes(q)) {
          el.classList.add('find-match');
          tileFindHits.push(el);
        }
      }
    }
    if (!tileFindHits.length) {
      tileFindIdx = -1;
      edFindCount.textContent = '0/0';
      return;
    }
    tileFindIdx = jumpDelta ? (tileFindIdx + jumpDelta + tileFindHits.length) % tileFindHits.length : 0;
    const hit = tileFindHits[tileFindIdx];
    hit.classList.add('find-match-cur');
    edFindCount.textContent = `${tileFindIdx + 1}/${tileFindHits.length}`;
    centrer(code, hit);
  };
  bFind.addEventListener('click', () => {
    edFindBar.hidden = !edFindBar.hidden;
    if (!edFindBar.hidden) { edFindInput.focus(); edFindInput.select(); runTileFind(0); }
    else { edFindInput.value = ''; runTileFind(0); }
  });
  edFindInput.addEventListener('input', () => runTileFind(0));
  edFindInput.addEventListener('keydown', ev => {
    if (ev.key === 'Enter') { ev.preventDefault(); runTileFind(ev.shiftKey ? -1 : 1); }
    else if (ev.key === 'Escape') { edFindBar.hidden = true; edFindInput.value = ''; runTileFind(0); }
  });
  bFindPrev.addEventListener('click', () => runTileFind(-1));
  bFindNext.addEventListener('click', () => runTileFind(1));
  bFindClose.addEventListener('click', () => { edFindBar.hidden = true; edFindInput.value = ''; runTileFind(0); });

  const edMore = creerMenuOverflow('multi-ed', [bPrevHunk, bNextHunk, bFind, bUndo, bCopyPath, bOpenOs, bCopyCode]);
  edTools.append(modeSeg, edMore, bFollow);
  edBar.append(edProgress, edTitleWrap, edTools);

  const code = document.createElement('div');
  code.className = 'multi-tile-code';
  const codePin = document.createElement('div');
  codePin.className = 'multi-code-pin';
  codePin.hidden = true;
  mainPane.append(tabs, edBar, edFindBar, code);

  // 3. Per-project 3-Tab Inspector (Preview / Activity / Changes)
  const sidePane = document.createElement('aside');
  sidePane.className = 'multi-tile-side';
  const inspTabsWrap = document.createElement('div');
  inspTabsWrap.className = 'insp-onglets multi-insp-tabs';
  inspTabsWrap.setAttribute('role', 'tablist');

  const mkInspTab = (key, labelKey, extraEl) => {
    const b = Object.assign(document.createElement('button'), { type: 'button', className: 'insp-tab' });
    b.setAttribute('role', 'tab');
    b.dataset.multiInsp = key;
    const lbl = Object.assign(document.createElement('span'), { textContent: t(labelKey) });
    b.append(lbl);
    if (extraEl) b.append(extraEl);
    b.addEventListener('click', () => {
      const cur = multiStates.get(st.cle), r = multiTileEls.get(st.cle);
      if (!cur || !r) return;
      cur.inspTab = key;
      appliquerPanneauxTuileMulti(r, cur);
      if (key === 'apercu' && cur.apercuBase && cur.apercuPage && !r.apercuFrame.src) {
        chargerApercuTuileMulti(r, cur, false);
      }
    });
    return b;
  };
  const inspDotApercu = Object.assign(document.createElement('span'), { className: 'insp-dot', hidden: true });
  const inspActCount = Object.assign(document.createElement('span'), { className: 'compte-pill', textContent: '0' });
  const inspChgCount = Object.assign(document.createElement('span'), { className: 'compte-pill', textContent: '0' });
  const tabApercu = mkInspTab('apercu', 'ui.studio.tab_preview', inspDotApercu);
  const tabActivite = mkInspTab('activite', 'ui.studio.tab_activity', inspActCount);
  const tabChg = mkInspTab('changements', 'ui.studio.tab_changes', inspChgCount);
  inspTabsWrap.append(tabApercu, tabActivite, tabChg);

  // Inspector pane: Preview
  const paneApercu = document.createElement('div');
  paneApercu.className = 'insp-panneau multi-insp-pane';
  paneApercu.dataset.multiInspPane = 'apercu';
  const apercuBar = document.createElement('div');
  apercuBar.className = 'apercu-barre';
  const apercuNom = Object.assign(document.createElement('span'), { className: 'apercu-nom doux', textContent: t('ui.studio.preview') });
  const apercuStatut = Object.assign(document.createElement('span'), { className: 'apercu-statut', hidden: true });
  const apercuActs = Object.assign(document.createElement('div'), { className: 'mini-actions' });
  const vpGroup = Object.assign(document.createElement('div'), { className: 'seg-group multi-vp-group' });
  const vpBtns = [
    ['desktop', '🖥', 'ui.studio.viewport_desktop'],
    ['tablet', '▭', 'ui.studio.viewport_tablet'],
    ['mobile', '▯', 'ui.studio.viewport_mobile'],
  ].map(([vp, icoTxt, tk]) => {
    const b = Object.assign(document.createElement('button'), {
      type: 'button', className: 'mini-btn seg-btn mini-ico', textContent: icoTxt, title: t(tk)
    });
    b.setAttribute('aria-pressed', String(vp === 'desktop'));
    b.addEventListener('click', () => {
      for (const x of vpBtns) x.setAttribute('aria-pressed', String(x === b));
      apercuFrame.classList.toggle('multi-vp-frame-tablet', vp === 'tablet');
      apercuFrame.classList.toggle('multi-vp-frame-mobile', vp === 'mobile');
    });
    return b;
  });
  vpGroup.append(...vpBtns);
  const apercuReload = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn mini-ico', textContent: '↻', title: t('ui.studio.reload_preview') });
  apercuReload.addEventListener('click', () => {
    const cur = multiStates.get(st.cle), r = multiTileEls.get(st.cle);
    if (cur && r && (cur.apercuCapture || (cur.apercuBase && cur.apercuPage))) chargerApercuTuileMulti(r, cur, true);
  });
  const apercuOpen = Object.assign(document.createElement('a'), { className: 'mini-btn mini-ico', target: '_blank', rel: 'noopener', hidden: true, textContent: '↗', title: t('ui.studio.open_preview') });
  apercuActs.append(vpGroup, apercuReload, apercuOpen);
  apercuBar.append(apercuNom, apercuStatut, apercuActs);
  const apercuCorps = document.createElement('div');
  apercuCorps.className = 'apercu-corps';
  const apercuEmpty = Object.assign(document.createElement('p'), { className: 'doux apercu-vide', textContent: t('ui.studio.preview_empty') });
  const apercuCapWrap = Object.assign(document.createElement('div'), { className: 'multi-capture-wrap', hidden: true });
  const apercuCapImg = Object.assign(document.createElement('img'), { className: 'multi-capture-img', alt: '' });
  apercuCapWrap.append(apercuCapImg);
  const apercuFrame = Object.assign(document.createElement('iframe'), { className: 'apercu-frame', hidden: true, title: t('ui.studio.preview_title') });
  apercuFrame.setAttribute('sandbox', 'allow-scripts allow-forms allow-same-origin');
  apercuCorps.append(apercuEmpty, apercuCapWrap, apercuFrame);
  paneApercu.append(apercuBar, apercuCorps);

  // Inspector pane: Activity
  const paneActivite = document.createElement('div');
  paneActivite.className = 'insp-panneau multi-insp-pane';
  paneActivite.dataset.multiInspPane = 'activite';
  const sideFeed = document.createElement('div');
  sideFeed.className = 'multi-side-feed';
  paneActivite.append(sideFeed);

  // Inspector pane: Changes
  const paneChg = document.createElement('div');
  paneChg.className = 'insp-panneau multi-insp-pane';
  paneChg.dataset.multiInspPane = 'changements';
  const chgList = document.createElement('div');
  chgList.className = 'chg-liste multi-chg-list';
  // Vague 3B: per-tile "Undo all" (parity with Solo #btn-annuler-tout), scoped to this tile's project
  const bUndoAll = Object.assign(document.createElement('button'), {
    type: 'button', className: 'mini-btn danger multi-undo-all-btn', hidden: true,
    textContent: t('ui.session.undo_all'), title: t('ui.session.undo_all_title')
  });
  bUndoAll.addEventListener('click', ev => {
    ev.stopPropagation();
    const count = Number(bUndoAll.dataset.count || '0');
    if (!count) return;
    const cur = multiStates.get(st.cle);
    confirmerAction(t('ui.session.undo_all_confirm_proj', { count, folder: nomDossier(cur ? cur.dossier : st.dossier) }), () => avecChargement(bUndoAll, async () => {
      const r = await api('mcp-annuler-tout', { port: st.port }).catch(e => ({ ok: false, message: e.message }));
      toast(r.message, !r.ok);
      sonderMultiMaintenant();
    }));
  });
  const chgBar = Object.assign(document.createElement('div'), { className: 'multi-chg-bar' });
  chgBar.append(bUndoAll);
  paneChg.append(chgBar, chgList);

  sidePane.append(inspTabsWrap, paneApercu, paneActivite, paneChg);
  body.append(treePane, mainPane, sidePane);

  // 4. Per-project bottom Terminal pane
  const termPane = document.createElement('div');
  termPane.className = 'multi-tile-term';
  const termHead = document.createElement('div');
  termHead.className = 'multi-term-head';
  const termTitleWrap = Object.assign(document.createElement('div'), { className: 'term-titre-wrap' });
  const termDot = Object.assign(document.createElement('span'), { className: 'term-dot' });
  const termTitle = Object.assign(document.createElement('span'), { textContent: t('ui.studio.terminal_title') });
  const termCount = Object.assign(document.createElement('span'), { className: 'compte-pill' });
  const termRunPill = Object.assign(document.createElement('span'), { className: 'compte-pill term-running-pill', hidden: true });
  termTitleWrap.append(termDot, termTitle, termCount, termRunPill);
  const termActs = Object.assign(document.createElement('div'), { className: 'mini-actions' });
  const bTermErrOnly = Object.assign(document.createElement('button'), {
    type: 'button', className: 'mini-btn btn-toggle', textContent: t('ui.studio.term_only_err'), title: t('ui.studio.term_only_err_title')
  });
  bTermErrOnly.setAttribute('aria-pressed', 'false');
  bTermErrOnly.addEventListener('click', () => {
    const cur = multiStates.get(st.cle), r = multiTileEls.get(st.cle);
    if (!cur || !r) return;
    cur.termErrorsOnly = !cur.termErrorsOnly;
    bTermErrOnly.setAttribute('aria-pressed', String(cur.termErrorsOnly));
    rendreTerminalTuileMulti(r, cur);
  });
  const bCopyTerm = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.studio.copy_terminal') });
  bCopyTerm.addEventListener('click', () => {
    const txt = termBody.innerText.trim();
    if (txt) copierTexte(txt);
  });
  const bClearTerm = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.studio.clear_terminal') });
  bClearTerm.addEventListener('click', () => {
    const cur = multiStates.get(st.cle), r = multiTileEls.get(st.cle);
    if (!cur || !r) return;
    cur.cmds.length = 0;
    cur.lastCmd = null;
    cur.dirtyTerm = true;
    rendreTerminalTuileMulti(r, cur);
  });
  termActs.append(bTermErrOnly, bCopyTerm, bClearTerm);
  termHead.append(termTitleWrap, termActs);
  const termBody = document.createElement('div');
  termBody.className = 'terminal multi-term-body';
  termBody.dataset.vide = t('ui.studio.terminal_empty');
  termPane.append(termHead, termBody);

  const foot = document.createElement('div');
  foot.className = 'multi-tile-foot';
  const cmdWrap = document.createElement('div');
  cmdWrap.className = 'multi-tile-cmd';
  const stats = document.createElement('span');
  stats.className = 'multi-tile-stats';
  foot.append(cmdWrap, stats);

  const cursor = document.createElement('div');
  cursor.className = 'agent-curseur multi-tile-curseur sortie';
  cursor.dataset.mode = 'nav';
  cursor.setAttribute('aria-hidden', 'true');
  cursor.innerHTML = CURSEUR_SVG_HTML;

  const ondes = document.createElement('div');
  ondes.className = 'multi-tile-ondes';
  ondes.setAttribute('aria-hidden', 'true');

  root.append(head, tilePlanPop, accessBox, direct, body, termPane, foot, ondes, cursor);
  const refs = {
    root, dot, ico, sbBadge, nom, ou, status, tilePlan, tilePlanTxt, tilePlanFill, tilePlanPop, bTree, bTerm, bInsp, bCopy, bControls, bZoom, bFocus,
    accessBox, direct,
    treePane, treeFilter, treeCount, treeAllBtn, treeModBtn, treeList,
    tabs, edBar, edProgress, edProgressFill, edBadge, edTitle, edStats,
    bPrevHunk, bNextHunk, bDiff, bCode, bFind, edFindBar, runTileFind, bUndo, bCopyPath, bOpenOs, bCopyCode, bFollow, code, codePin,
    sidePane, inspTabs: [tabApercu, tabActivite, tabChg], inspPanes: [paneApercu, paneActivite, paneChg],
    inspDotApercu, inspActCount, inspChgCount,
    apercuNom, apercuStatut, apercuOpen, apercuEmpty, apercuCapWrap, apercuCapImg, apercuFrame,
    sideFeed, chgList, bUndoAll,
    termPane, termDot, termCount, termRunPill, termBody,
    foot, cmdWrap, stats, cursor, ondes,
    directSig: '', footSig: '', planSig: ''
  };
  appliquerPanneauxTuileMulti(refs, st);
  multiTileEls.set(st.cle, refs);
  return refs;
}

function majPinTuileMulti(refs, st) {
  const pin = refs.codePin;
  if (!pin) return;
  if (voirCurseur && ANIME && refs.cursor && refs.cursor.classList.contains('pret') && !refs.cursor.classList.contains('sortie')) {
    pin.hidden = true;
    return;
  }
  const enCours = (st.mcp && Array.isArray(st.mcp.enCours)) ? st.mcp.enCours : [];
  const info = st.selectedFile ? st.files.get(st.selectedFile) : null;
  let mode = '', label = '';
  if (enCours.length > 0) {
    const a = enCours[0];
    const m = modeCurseurPourOutil(a.outil);
    mode = (m === 'edit' || m === 'read' || m === 'search' || m === 'cmd') ? m : 'read';
    const cible = a.cible ? (String(a.cible).split(/[\\/]/).pop() || a.cible) : a.outil;
    label = `${CURSEUR_MODE_ICOS[mode] || '✦'} ${cible}`;
  } else if (info && st.lastEventTs && (Date.now() - st.lastEventTs < 8000)) {
    if (info.etat === 'r') {
      mode = 'read';
      const plage = info.debut ? `:${info.debut}${info.fin ? '-' + info.fin : '+'}` : '';
      label = `📖 ${info.chemin.split('/').pop()}${plage}`;
    } else {
      mode = 'edit';
      const diffTxt = (info.plus || info.moins) ? ` +${info.plus}/-${info.moins}` : '';
      label = `✏️ ${info.chemin.split('/').pop()}${diffTxt}`;
    }
  }
  if (!label) {
    pin.hidden = true;
    return;
  }
  pin.hidden = false;
  pin.className = `multi-code-pin mode-${mode}`;
  pin.textContent = label;
}

const MULTI_RELANCE_MS = 5000;   // a failed read is tried again by a later redraw, never by its own answer
// Loads the part of a file a tile needs, then redraws it once.
function chargerCodeTuileMulti(refs, st, info, offset) {
  info._multiFetching = true;
  chargerFenetreFichier(info, offset, MULTI_LINES_MAX, st.port).then(fetched => {
    info._multiFetching = false;
    if (fetched && fetched.ok && Array.isArray(fetched.lignesHtml)) {
      info.lignesHtml = fetched.lignesHtml;
      info.winDebut = fetched.debut || offset;
      info.winFin = fetched.fin || (info.winDebut + info.lignesHtml.length - 1);
      info._multiReessai = 0;
    } else {
      info._multiReessai = Date.now() + MULTI_RELANCE_MS;
      if (!info.lignesHtml && !info.raison && !info.erreur) info.raison = 'unknown';
    }
    if (st.selectedFile === info.chemin && !st.animating) rendreCodeTuileMulti(refs, st);
  });
}
function rendreCodeTuileMulti(refs, st, opts = {}) {
  const differeLecture = !!(opts && opts.differeLecture);
  const pourLecture = !!(opts && (opts.pourLecture || opts.differeLecture));
  const code = refs.code;
  const info = (opts && opts.entreeOverride)
    ? opts.entreeOverride
    : (st.selectedFile ? st.files.get(st.selectedFile) : null);
  if (refs.bDiff) refs.bDiff.setAttribute('aria-pressed', String(st.editorMode !== 'code'));
  if (refs.bCode) refs.bCode.setAttribute('aria-pressed', String(st.editorMode === 'code'));
  if (refs.bFollow) {
    refs.bFollow.setAttribute('aria-pressed', String(st.followLive));
    refs.bFollow.textContent = st.followLive ? t('ui.studio.follow_live') : t('ui.studio.paused_live');
  }
  if (!info) {
    if (refs.edBadge) refs.edBadge.hidden = true;
    if (refs.edTitle) { refs.edTitle.textContent = t('ui.studio.editor_idle'); refs.edTitle.title = ''; }
    if (refs.edStats) refs.edStats.hidden = true;
    if (refs.bUndo) refs.bUndo.hidden = true;
    if (refs.bPrevHunk) refs.bPrevHunk.disabled = true;
    if (refs.bNextHunk) refs.bNextHunk.disabled = true;
    if (refs.bCopyPath) refs.bCopyPath.disabled = true;
    if (refs.bOpenOs) refs.bOpenOs.disabled = true;
    if (refs.bCopyCode) refs.bCopyCode.disabled = true;
    code.replaceChildren(refs.codePin, Object.assign(document.createElement('div'), {
      className: 'multi-code-vide',
      textContent: t('ui.studio.multi_waiting')
    }));
    majPinTuileMulti(refs, st);
    return;
  }
  majEnteteCodeTuile(refs, info);
  if (refs.bUndo) refs.bUndo.hidden = !info.changeId;
  if (refs.bCopyCode) refs.bCopyCode.disabled = info.avant === null && info.apres === null && !info.ops && !info.lignesHtml && (!info.existe || !!info.raison);

  const ext = (info.chemin.split('.').pop() || '').toLowerCase();
  const frag = document.createDocumentFragment();
  let scrollTarget = null;
  const wantDiff = st.editorMode !== 'code' && !pourLecture;

  const baseNum = info.winDebut || 1;
  const debutInit = Number(info.debut) || 0;
  const multiHorsFenetre = Array.isArray(info.lignesHtml) && info.lignesHtml.length > 0 && debutInit > 0
    && (debutInit < baseNum || debutInit > (baseNum + info.lignesHtml.length - 1));
  if (multiHorsFenetre && info.existe && !info._multiFetching && !(info._multiReessai > Date.now())) {
    chargerCodeTuileMulti(refs, st, info, Math.max(1, debutInit - 20));
  }

  if (wantDiff && Array.isArray(info.ops) && info.ops.length) {
    if (!info._intraDone) {
      enrichirOpsDiffIntra(info.ops);
      info._intraDone = true;
    }
    let startIdx = 0;
    if (info.ops.length > MULTI_LINES_MAX) {
      const firstChg = info.ops.findIndex(o => { const tp = opType(o); return tp === '+' || tp === '-'; });
      startIdx = firstChg >= 0 ? Math.max(0, firstChg - 15) : 0;
    }
    const slice = info.ops.slice(startIdx, startIdx + MULTI_LINES_MAX);
    for (const o of slice) {
      const tp = opType(o);
      const d = construireLigneDiffEl(o, ext, true);
      if (!scrollTarget && (tp === '+' || tp === '-')) scrollTarget = d;
      frag.append(d);
    }
  } else if (!wantDiff && Array.isArray(info.ops) && info.ops.length && !info.lignesHtml && info.apres === null) {
    const cleanOps = info.ops.filter(o => { const tp = opType(o); return tp !== '-' && tp !== '…' && tp !== 'saut'; }).slice(0, MULTI_LINES_MAX);
    for (const o of cleanOps) {
      const d = document.createElement('div');
      d.className = 'l';
      d.dataset.n = o.n || '';
      d.innerHTML = o.h !== undefined ? o.h : surligner(opText(o), ext);
      frag.append(d);
    }
  } else if (Array.isArray(info.lignesHtml) && info.lignesHtml.length) {
    const debut = Number(info.debut) || 0;
    const fin = Number(info.fin) || (debut ? debut + 25 : 0);
    const marquerToutLu = pourLecture && debut === 0;
    const inWin = debut >= baseNum && debut <= (baseNum + info.lignesHtml.length - 1);
    const relDebut = inWin ? (debut - baseNum) : 0;
    const startIdx = relDebut > 10 ? Math.min(Math.max(0, info.lignesHtml.length - 1), relDebut - 8) : 0;
    const endIdx = Math.min(info.lignesHtml.length, startIdx + MULTI_LINES_MAX);
    const built = construireFragmentCodeLignes({
      lignesHtml: info.lignesHtml,
      baseNum,
      startIdx,
      endIdx,
      debut,
      fin,
      marquerToutLu,
      differeLecture,
    });
    scrollTarget = built.premiereLue;
    frag.append(built.frag);
  } else {
    const txt = info.existe ? (info.apres ?? '') : (info.avant ?? '');
    if (!txt) {
      if (info.existe && !info.raison && !info.erreur && !info._multiFetching && !info.lignesHtml) {
        const targetOffset = (Number(info.debut) || 0) > 0 ? Math.max(1, Number(info.debut) - 20) : 1;
        code.replaceChildren(refs.codePin, Object.assign(document.createElement('div'), {
          className: 'multi-code-vide',
          textContent: t('ui.studio.loading_chunk')
        }));
        majPinTuileMulti(refs, st);
        chargerCodeTuileMulti(refs, st, info, targetOffset);
        return;
      }
      code.replaceChildren(refs.codePin, info.existe !== false && IMAGE_STUDIO.test(info.chemin) ? imageStudio(info.chemin, st.port) : Object.assign(document.createElement('div'), {
        className: 'multi-code-vide' + (info.raison === 'binary' ? ' studio-binary-notice' : ''),
        textContent: raisonTexteStudio(info)
      }));
      majPinTuileMulti(refs, st);
      return;
    }
    const debut = Number(info.debut) || 0;
    const fin = Number(info.fin) || (debut ? debut + 25 : 0);
    const marquerToutLu = pourLecture && debut === 0;
    const built = construireFragmentCodeLignes({
      texte: txt,
      ext,
      maxLines: MULTI_LINES_MAX,
      debut,
      fin,
      marquerToutLu,
      differeLecture,
    });
    scrollTarget = built.premiereLue;
    frag.append(built.frag);
  }
  if (scrollTarget && !differeLecture) scrollTarget.classList.add('multi-line-active');
  code.replaceChildren(refs.codePin, frag);
  code.dataset.hunkIdx = '-1';
  const hasHunks = collecterHunksEditeur(code).length > 0;
  if (refs.bPrevHunk) refs.bPrevHunk.disabled = !hasHunks;
  if (refs.bNextHunk) refs.bNextHunk.disabled = !hasHunks;
  majPinTuileMulti(refs, st);
  if (refs.edFindBar && !refs.edFindBar.hidden && typeof refs.runTileFind === 'function') {
    refs.runTileFind(0);
  }
  if (scrollTarget) {
    code.scrollTop = Math.max(0, scrollTarget.offsetTop - code.clientHeight * 0.25);
  }
}

function majTuileMulti(st, forceAll = false, fromAnim = false) {
  let refs = multiTileEls.get(st.cle);
  if (!refs) refs = creerTuileMulti(st);
  const m = st.mcp;
  const enCours = (m && Array.isArray(m.enCours)) ? m.enCours : [];
  const derniers = (m && Array.isArray(m.derniers)) ? m.derniers : [];
  const isActif = enCours.length > 0;
  const isErr = !!(m && m.tunnelErreur);
  const isFlash = st.lastEventTs && (Date.now() - st.lastEventTs < 1200);

  refs.root.classList.toggle('actif', isActif);
  refs.root.classList.toggle('selectionne', st.cle === cleCibleMulti());
  refs.root.classList.toggle('tile-zoomed', multiZoomPort === st.cle);
  refs.root.classList.toggle('flash', !isActif && isFlash);
  const isEditing = enCours.some(a => /^(write_file|write_files|edit_file|apply_patch)$/.test(a.outil));
  refs.root.classList.toggle('en-edition-live', isEditing);
  refs.root.classList.toggle('bloque-alerte', st.accessRequests.length > 0 || isErr);
  majIconeProjetEl(refs.ico, st.dossier);
  if (refs.sbBadge) refs.sbBadge.hidden = !st.sandbox;
  const folderName = nomDossier(st.dossier);
  const nomTuile = st.agent ? nomAgentMulti(st.agent) : folderName;
  refs.nom.textContent = nomTuile;
  const ou = st.agent ? ongletsAgents.get(st.agent.sessions[0].id) : null;
  const ouTexte = st.agent ? ouEstAgent(st.agent.sessions[0].id) : '';
  refs.nom.title = st.agent ? [nomTuile, ouTexte, st.dossier].filter(Boolean).join('\n') : st.dossier;
  refs.ou.textContent = ou ? ou.profil || ou.compte : '';
  refs.ou.title = ouTexte;
  refs.ou.hidden = !refs.ou.textContent;
  const tileLinkOk = m && (m.lienValide !== undefined ? !!m.lienValide : !!m.lien);
  refs.bCopy.disabled = !tileLinkOk;
  refs.bCopy.title = (tileLinkOk && m && m.lien)
    ? t('ui.session.copy_link_proj_title', { folder: folderName, url: m.lien })
    : t('ui.studio.multi_copy_link');
  if (refs.bControls) refs.bControls.title = t('ui.studio.multi_controls_btn_title', { folder: folderName });
  if (refs.bZoom) {
    const zoomed = multiZoomPort === st.cle;
    refs.bZoom.setAttribute('aria-pressed', String(zoomed));
    refs.bZoom.title = zoomed ? t('ui.studio.multi_zoom_exit_title') : t('ui.studio.multi_zoom_title');
  }
  refs.bFocus.textContent = '↗ ' + t('ui.studio.multi_focus');
  refs.bFocus.title = t('ui.studio.multi_focus_title');

  const nextTileDotCls = 'multi-tile-dot ' + (isActif ? 'actif' : isErr ? 'err' : 'ok');
  if (refs.dot.className !== nextTileDotCls) refs.dot.className = nextTileDotCls;
  let statusTxt = t('ui.studio.status_idle');
  let statusCls = 'multi-tile-status';
  if (isActif) {
    const cat = categorieOutil(enCours[0].outil);
    const key = cat === 'read' ? 'ui.studio.status_reading'
      : cat === 'write' ? 'ui.studio.status_editing'
      : cat === 'cmd' ? 'ui.studio.status_running'
      : 'ui.studio.status_working';
    const baseTxt = enCours.length >= 2 ? t('ui.studio.status_multi', { count: enCours.length }) : t(key);
    const callKey = `p:${st.cle}:${cleAppelActif(enCours[0])}`;
    const t0 = debutAppelMs(enCours[0], callKey);
    refs.status.dataset.callKey = callKey;
    refs.status.dataset.baseTxt = baseTxt;
    delete refs.status.dataset.idleSince;
    statusTxt = `${baseTxt} · ${formaterChronoActif(t0)}`;
    statusCls += ' actif';
    if (refs.edProgress && refs.edProgressFill && !refs.root.dataset.animProgress) {
      refs.edProgress.hidden = false;
      const pct = Math.min(0.94, 0.22 + ((Date.now() - t0) / 8000) * 0.72);
      refs.edProgressFill.style.transform = `scaleX(${pct.toFixed(2)})`;
    }
  } else {
    delete refs.status.dataset.callKey;
    delete refs.status.dataset.baseTxt;
    if (refs.edProgress && !refs.root.dataset.animProgress) refs.edProgress.hidden = true;
    if (isErr) {
      delete refs.status.dataset.idleSince;
      statusTxt = t('ui.bar.tunnel_error');
      statusCls += ' err';
    } else {
      const inact = obtenirInactiviteMcp(m);
      if (inact && inact.idleSec >= 5) {
        refs.status.dataset.idleSince = String(inact.sinceMs);
        statusTxt = t('ui.studio.status_idle_since', { dur: formaterDureeCompacte(inact.idleSec) });
        statusCls += (agentIdleAlertMin > 0 && inact.idleSec >= agentIdleAlertMin * 60) ? ' idle-warn' : ' idle';
      } else {
        delete refs.status.dataset.idleSince;
      }
    }
  }
  const showStatusPill = isActif || isErr || Boolean(refs.status.dataset.idleSince);
  refs.status.hidden = !showStatusPill;
  refs.dot.title = statusTxt;
  if (refs.status.className !== statusCls) refs.status.className = statusCls;
  if (showStatusPill && refs.status.textContent !== statusTxt) refs.status.textContent = statusTxt;
  if (refs.tilePlan) {
    const pl = m && m.plan;
    const hasPl = Boolean(pl && pl.hasPlan && Number(pl.totalSteps || 0) > 0);
    refs.tilePlan.hidden = !hasPl;
    if (hasPl) {
      const done = Number(pl.doneSteps || 0), tot = Number(pl.totalSteps || 0);
      refs.tilePlanTxt.textContent = `🗺 ${done}/${tot}`;
      refs.tilePlanFill.style.width = `${Math.round((done / tot) * 100)}%`;
      refs.tilePlan.title = t('ui.studio.multi_plan_toggle_title', { folder: folderName }) + (pl.nextStepTitle ? ` · ${pl.nextStepTitle}` : '');
      if (refs.tilePlanPop) {
        const goals = Array.isArray(pl.goals) ? pl.goals.filter(Boolean) : [];
        const steps = Array.isArray(pl.steps) ? pl.steps : [];
        const pSig = `${done}/${tot}|${goals.join(';')}|${steps.map(s => `${s.id}:${s.status}:${s.title}`).join('|')}`;
        if (refs.planSig !== pSig) {
          refs.planSig = pSig;
          const frag = document.createDocumentFragment();
          if (goals.length) {
            frag.append(Object.assign(document.createElement('div'), { className: 'plan-pop-goal', textContent: goals[0] }));
          }
          const icoMap = { done: '✓', in_progress: '▶', blocked: '!', pending: '○' };
          for (const s of steps) {
            const stName = String(s.status || 'pending');
            const row = Object.assign(document.createElement('div'), { className: `plan-step-row ${stName}` });
            row.append(
              Object.assign(document.createElement('span'), { className: 'plan-step-ico', textContent: icoMap[stName] || '○' }),
              Object.assign(document.createElement('span'), { textContent: s.title || s.id || '' })
            );
            frag.append(row);
          }
          refs.tilePlanPop.replaceChildren(frag);
        }
      }
    } else if (refs.tilePlanPop && !refs.tilePlanPop.hidden) {
      refs.tilePlanPop.hidden = true;
      refs.tilePlan.setAttribute('aria-expanded', 'false');
    }
  }

  // Pending access requests inline
  if (st.dirtyAccess || forceAll) {
    st.dirtyAccess = false;
    if (!st.accessRequests.length) {
      refs.accessBox.hidden = true;
      refs.accessBox.replaceChildren();
    } else {
      refs.accessBox.hidden = false;
      refs.accessBox.replaceChildren(...st.accessRequests.map(r => {
        const row = document.createElement('div');
        row.className = 'multi-access-row';
        const info = document.createElement('span');
        const agent = libelleSessionAlerte(r.sessionId || '', r, (st.mcp && st.mcp.sessions) || []);
        if (agent && agent !== 'Agent') {
          const badge = Object.assign(document.createElement('span'), { className: 'sess-tag', textContent: agent });
          info.append(badge, document.createTextNode(' '));
        }
        const strong = Object.assign(document.createElement('strong'), { textContent: `[${r.kind}] ${r.target}` });
        const reason = Object.assign(document.createElement('span'), { className: 'doux', textContent: r.reason ? ' — ' + r.reason : '' });
        info.append(strong, reason);
        const btns = document.createElement('div');
        btns.className = 'multi-access-btns';
        const mk = (lbl, decision, cls) => {
          const b = Object.assign(document.createElement('button'), { type: 'button', className: cls, textContent: lbl });
          b.addEventListener('click', async () => {
            b.disabled = true;
            await repondreAcces(r.id, decision, st.port);
            b.disabled = false;
            st.dirtyAccess = true;
            sonderMultiMaintenant();
          });
          return b;
        };
        btns.append(
          mk(t('ui.access.allow_session'), 'session', 'mini-btn principal'),
          mk(t('ui.access.allow_always'), 'always', 'mini-btn'),
          mk(t('ui.access.deny'), 'deny', 'mini-btn danger'),
        );
        row.append(info, btns);
        return row;
      }));
    }
  }

  // Live tool strip: reconcile active pills in-place so timers never reset their sweeping CSS animation
  refs.direct.dataset.vide = t('ui.studio.waiting');
  const portPrefix = `p:${st.cle}:`;
  const multiActiveKeys = new Set();
  const activeEntries = enCours.map(a => {
    const key = `${portPrefix}${cleAppelActif(a)}`;
    multiActiveKeys.add(key);
    debutAppelMs(a, key);
    return { a, key };
  });
  for (const k of [...activeStartTimes.keys()]) {
    if (k.startsWith(portPrefix) && !multiActiveKeys.has(k)) activeStartTimes.delete(k);
  }
  const doneList = derniers.slice(0, 6).map(a => ({ cls: a.ok ? 'fait' : 'rate', a }));
  const dSig = [
    ...activeEntries.map(x => `actif:${x.key}`),
    ...doneList.map(x => `${x.cls}:${x.a.id ?? ''}:${x.a.outil}:${x.a.cible || ''}:${x.a.ms ?? ''}`)
  ].join('|');
  if (refs.directSig !== dSig) {
    refs.directSig = dSig;
    const existingActive = new Map();
    for (const el of [...refs.direct.querySelectorAll('.multi-pill.actif[data-call-key]')]) {
      const k = el.dataset.callKey || '';
      if (k && multiActiveKeys.has(k)) existingActive.set(k, el);
    }
    const buildMultiPill = (cls, a, callKey = '') => {
      const cat = categorieOutil(a.outil);
      const el = document.createElement('span');
      el.className = `multi-pill ${cls} op-${cat}`;
      if (callKey) el.dataset.callKey = callKey;
      el.title = `${a.outil}${a.cible ? ' — ' + a.cible : ''}`;
      const icoEl = document.createElement('span');
      icoEl.textContent = ICONES[a.outil] || '🤖';
      const bEl = Object.assign(document.createElement('b'), { textContent: a.outil });
      el.append(icoEl, bEl);
      if (a.cible) {
        const nomCible = String(a.cible).split(/[\\/]/).pop() || a.cible;
        el.append(Object.assign(document.createElement('small'), { textContent: nomCible }));
      }
      if (cls === 'actif') {
        const t0 = debutAppelMs(a, callKey);
        el.append(Object.assign(document.createElement('span'), { className: 'multi-ms', textContent: formaterChronoActif(t0) }));
      } else if (typeof a.ms === 'number') {
        el.append(Object.assign(document.createElement('span'), { className: 'multi-ms', textContent: `${cls === 'rate' ? '✗' : '✓'} ${formaterMs(a.ms)}` }));
      }
      const chCible = String(a.cible || '').replace(/:\d+(?:-\d+|\+)?$/, '').replace(/\s+\(\d+\s+(?:ln|edits)\)$/, '');
      if (chCible && st.files.has(chCible)) {
        el.classList.add('cliquable');
        el.addEventListener('click', () => {
          st.codeRenderToken++;
          st.selectedFile = chCible;
          st.followLive = st.tabOrder[0] === chCible;
          st.dirtyTabs = true;
          st.dirtyCode = true;
          majTuileMulti(st);
        });
      }
      return el;
    };
    const nextNodes = [
      ...activeEntries.map(({ a, key }) => existingActive.get(key) || buildMultiPill('actif', a, key)),
      ...doneList.map(({ cls, a }) => buildMultiPill(cls, a))
    ];
    // Remove stale pills without detaching surviving active pills
    const nextSet = new Set(nextNodes);
    for (const child of [...refs.direct.children]) {
      if (!nextSet.has(child)) child.remove();
    }
    let cursor = refs.direct.firstChild;
    for (const node of nextNodes) {
      if (node !== cursor) refs.direct.insertBefore(node, cursor);
      else cursor = cursor.nextSibling;
    }
  }

  // File tree (left pane — skip clobbering while tile is mid-animation unless invoked by animation step)
  if ((st.dirtyTree || forceAll) && (!st.animating || fromAnim || forceAll)) {
    st.dirtyTree = false;
    rendreArbreTuileMulti(refs, st);
  }

  // 3-tab Inspector (Preview / Activity / Changes)
  if (st.apercuDirty || (forceAll && ((st.apercuCapture && st.apercuCapture.name) || (st.apercuBase && st.apercuPage && !st.apercuLoadedUrl)))) {
    st.apercuDirty = false;
    chargerApercuTuileMulti(refs, st, !!(st.apercuLoadedUrl || (st.apercuCapture && st.apercuCapture.name)));
  }
  if (st.dirtyFeed || forceAll) {
    st.dirtyFeed = false;
    if (refs.inspActCount) refs.inspActCount.textContent = String(st.feed.length);
    refs.sideFeed.replaceChildren(...st.feed.map(item => {
      const row = document.createElement('div');
      row.className = 'multi-side-item' + (item.chemin && st.files.has(item.chemin) ? ' cliquable' : '');
      row.title = item.chemin || item.txt;
      const icoS = document.createElement('span');
      icoS.textContent = item.ico;
      const txtS = Object.assign(document.createElement('span'), { className: 'multi-side-txt', textContent: item.txt });
      const metaS = Object.assign(document.createElement('span'), { className: 'multi-side-meta', textContent: item.meta });
      row.append(icoS, txtS, metaS);
      if (item.chemin && st.files.has(item.chemin)) {
        row.addEventListener('click', () => ouvrirFichierTuileMulti(st, item.chemin));
      }
      return row;
    }));
    rendreChangementsTuileMulti(refs, st);
  }
  if (refs.bUndoAll) {
    const annulables = nbChangementsActifs(st.mcp);
    refs.bUndoAll.hidden = annulables < 2 || !!st.agent; // it undoes the whole project, not one agent
    refs.bUndoAll.dataset.count = String(annulables);
  }

  // Bottom Terminal pane: reconcile live running commands in-place without rebuilding history on every poll
  if (st.dirtyTerm || forceAll) {
    st.dirtyTerm = false;
    rendreTerminalTuileMulti(refs, st);
  } else {
    synchroniserTerminalTuileMulti(refs, st);
  }
  appliquerPanneauxTuileMulti(refs, st);

  // File tabs (skip clobbering while tile is mid-animation unless invoked by animation step)
  if ((st.dirtyTabs || forceAll) && (!st.animating || fromAnim || forceAll)) {
    const prevMultiTabs = new Set([...refs.tabs.children].map(el => el.title));
    st.dirtyTabs = false;
    refs.tabs.replaceChildren(...st.tabOrder.slice(0, 8).map(ch => {
      const info = st.files.get(ch);
      const b = document.createElement('button');
      b.type = 'button';
      b.className = 'multi-tab' + (ANIME && prevMultiTabs.size && !prevMultiTabs.has(ch) ? ' ed-tab-entree' : '');
      b.setAttribute('role', 'tab');
      b.setAttribute('aria-selected', String(st.selectedFile === ch));
      b.title = ch;
      const dotF = Object.assign(document.createElement('span'), { className: 'ed-tab-dot' + (!info.existe ? ' del' : info.etat === 'r' ? ' lu' : '') });
      const nomF = Object.assign(document.createElement('span'), { textContent: ch.split('/').pop() });
      b.append(dotF, nomF);
      if (info && (info.plus || info.moins)) {
        b.append(Object.assign(document.createElement('span'), { className: 'multi-tab-diff', textContent: `+${info.plus}/-${info.moins}` }));
      }
      b.addEventListener('click', () => montrerFichierTuile(st, ch));
      return b;
    }));
  }

  // Code / diff preview (skip clobbering while tile is mid-animation, queued, or inspecting a past Multi timeline step)
  if ((st.dirtyCode || forceAll) && !st.animating && st.animQueue.length === 0 && (multiLiveFollow || forceAll || fromAnim)) {
    st.dirtyCode = false;
    rendreCodeTuileMulti(refs, st);
  } else if (!st.animating) {
    majPinTuileMulti(refs, st);
  }

  // Live in-flight cursor tracking inside tile when an agent tool call or access request is active
  if (enCours.length > 0) refs.root.dataset.liveMode = modeCurseurPourOutil(enCours[0].outil);
  else delete refs.root.dataset.liveMode;
  if (!st.animating && vueMultiActive && ongletActuel === 'studio' && voirCurseur && ANIME) {
    if (st.accessRequests.length > 0 && !refs.accessBox.hidden) {
      const r0 = st.accessRequests[0];
      deplacerCurseurTuile(refs, st, refs.accessBox, `[${r0.kind}] ${r0.target}`, { mode: 'access', vite: true, ratioX: 0.25 });
    } else if (enCours.length > 0) {
      const a = enCours[0];
      const mode = modeCurseurPourOutil(a.outil);
      const nomCible = a.cible ? (String(a.cible).split(/[\\/]/).pop() || a.cible) : '';
      const lbl = nomCible ? `${a.outil} · ${nomCible}` : a.outil;
      let cibleEl = refs.direct.querySelector('.multi-pill.actif') || refs.direct;
      if (mode === 'edit') cibleEl = refs.code.querySelector('.multi-line-active') || refs.code;
      else if (mode === 'cmd') cibleEl = (refs.termPane && refs.termPane.offsetHeight > 0) ? refs.termBody : refs.foot;
      else if (mode === 'read') cibleEl = refs.code.querySelector('.ligne-lue, .multi-line-active') || refs.code;
      deplacerCurseurTuile(refs, st, cibleEl, lbl, { mode, vite: true, ratioX: 0.28 });
    }
  }

  // Footer: latest command + stats
  const liveCmd = enCours.find(a => categorieOutil(a.outil) === 'cmd');
  const cmdInfo = liveCmd
    ? { commande: liveCmd.cible || liveCmd.outil, running: true, ok: true, sortie: '' }
    : st.lastCmd;
  const callsCount = (m && typeof m.appels === 'number') ? m.appels : 0;
  const fSig = `${cmdInfo ? cmdInfo.commande + ':' + cmdInfo.running + ':' + cmdInfo.ok : ''}|${st.editedCount}|${st.cmdCount}|${callsCount}|${langue}`;
  if (refs.footSig !== fSig || forceAll) {
    refs.footSig = fSig;
    refs.cmdWrap.replaceChildren();
    if (cmdInfo) {
      const badge = Object.assign(document.createElement('span'), {
        className: 'term-badge ' + (cmdInfo.running ? 'run' : (cmdInfo.ok ? 'ok' : 'ko')),
        textContent: cmdInfo.running ? t('ui.studio.term_badge_running') : (cmdInfo.ok ? 'OK' : 'ERR')
      });
      const txt = Object.assign(document.createElement('span'), {
        className: 'multi-tile-cmd-txt',
        textContent: '$ ' + cmdInfo.commande,
        title: cmdInfo.sortie ? `$ ${cmdInfo.commande}\n${cmdInfo.sortie.slice(0, 240)}` : '$ ' + cmdInfo.commande
      });
      refs.cmdWrap.append(badge, txt);
    }
    refs.stats.textContent = t('ui.studio.multi_stats', {
      edited: st.editedCount,
      cmds: st.cmdCount,
      calls: callsCount
    });
  }
}

const MULTI_ACTIVE_IDLE_MS = 60000;
function rendreGrilleMulti(forceAll = false) {
  const grid = $('#studio-multi-grid');
  if (!grid || !vueMultiActive) return;

  const fq = (multiFilterQuery || '').trim().toLowerCase();
  const visibles = ordreVisiblesMulti(sectionsMulti().filter(inst => {
    if (fq) {
      const hay = `${nomDossier(inst.dossier)} ${inst.dossier || ''} :${inst.port} ${inst.agent ? nomAgentMulti(inst.agent) : ''}`.toLowerCase();
      if (!hay.includes(fq)) return false;
    }
    if (!vueMultiActifsSeulement) return true;
    const st = multiStates.get(cleSection(inst));
    if (!st) return false;
    const enCours = (st.mcp && Array.isArray(st.mcp.enCours)) ? st.mcp.enCours.length : 0;
    const recent = st.lastEventTs && (Date.now() - st.lastEventTs < MULTI_ACTIVE_IDLE_MS);
    return enCours > 0 || recent || st.accessRequests.length > 0;
  }));
  if (multiZoomPort && !visibles.some(i => cleSection(i) === multiZoomPort)) {
    multiZoomPort = 0;
  }
  grid.classList.toggle('multi-zoomed', !!multiZoomPort);

  if (!visibles.length) {
    grid.replaceChildren(Object.assign(document.createElement('div'), {
      className: 'studio-multi-vide',
      textContent: t('ui.studio.multi_no_active')
    }));
    appliquerGeometrieMulti(true);
    return;
  }

  // Keep existing tile DOM nodes in order without detaching them unnecessarily
  const emptyEl = grid.querySelector('.studio-multi-vide');
  if (emptyEl) emptyEl.remove();

  const desiredNodes = visibles.map(inst => {
    const st = obtenirEtatMulti(inst);
    majTuileMulti(st, forceAll);
    return multiTileEls.get(st.cle).root;
  });
  const desiredSet = new Set(desiredNodes);
  for (const child of [...grid.children]) {
    if (!desiredSet.has(child)) child.remove();
  }
  desiredNodes.forEach((node, idx) => {
    if (grid.children[idx] !== node) grid.insertBefore(node, grid.children[idx] || null);
  });
  appliquerGeometrieMulti();
}

function fermerFluxMultiSSE() {
  if (multiSseSource) {
    try { multiSseSource.close(); } catch {}
    multiSseSource = null;
  }
  multiSseKey = '';
  multiSseActif = false;
}

function construireQueryMulti(mode) {
  const qs = new URLSearchParams();
  qs.set('mode', mode);
  if (mode === 'activity') {
    if (instancePort) qs.set('exclude', String(instancePort));
    return qs.toString();
  }
  const seqs = [];
  const trees = [];
  for (const inst of instancesConnues) {
    const st = obtenirEtatMulti(inst);
    seqs.push(`${inst.port}:${st.seq || 0}`);
    if (!st.treeLoaded) trees.push(String(inst.port));
  }
  if (seqs.length) qs.set('seqs', seqs.join(','));
  if (trees.length) qs.set('trees', trees.join(','));
  return qs.toString();
}

function lancerAnimationsMultiEnAttente() {
  if (!vueMultiActive || ongletActuel !== 'studio') return;
  for (const st of multiStates.values()) {
    if (!st.animating && st.animQueue.length) {
      const refs = multiTileEls.get(st.cle);
      if (refs && refs.root.isConnected) jouerSceneTuileMulti(st);
    }
  }
}

function appliquerPayloadMulti(data) {
  if (!data || !data.ok) return false;
  if (data.mode === 'activity') {
    const activeNames = Array.isArray(data.active)
      ? data.active.map(a => nomDossier(a.dossier)).filter(Boolean)
      : [];
    const dot = $('#studio-multi-dot');
    const btn = $('#studio-vue-multi');
    if (dot) dot.hidden = activeNames.length === 0;
    if (btn) btn.title = activeNames.length ? t('ui.studio.multi_other_active', { projects: activeNames.join(', ') }) : '';
    return activeNames.length > 0;
  }
  let anyActive = !!data.active;
  const items = Array.isArray(data.items) ? data.items : [];
  for (const item of items) {
    const inst = instancesConnues.find(i => i.port === item.port) || {
      port: item.port,
      dossier: item.dossier || '',
      sandbox: !!item.sandbox,
    };
    if (recevoirMulti(inst, item.mcp, item.scene)) anyActive = true;
  }
  if (String(sectionsMulti().length) !== $('#studio-multi-count').textContent) majVueMultiUI(); // an agent came or left
  if (vueMultiActive) {
    rendreGrilleMulti(false);
    majStatutGlobalMulti();
    lancerAnimationsMultiEnAttente();
    if ($('#studio-seance-drawer') && !$('#studio-seance-drawer').hidden && typeof majTiroirSeance === 'function') {
      majTiroirSeance();
    }
  }
  return anyActive;
}

function syncFluxMultiSSE(forceReconnect = false) {
  const canStream = typeof EventSource === 'function'
    && !document.hidden
    && ongletActuel === 'studio'
    && peutMulti()
    && Boolean(JETON);
  if (!canStream) {
    fermerFluxMultiSSE();
    return;
  }
  const mode = vueMultiActive ? 'full' : 'activity';
  const portsSig = instancesConnues.map(i => i.port).sort((a, b) => a - b).join(',');
  const nextKey = `${mode}|${portsSig}|${mode === 'activity' ? instancePort : ''}`;
  if (!forceReconnect && multiSseSource && multiSseKey === nextKey && multiSseSource.readyState !== 2) {
    return;
  }
  fermerFluxMultiSSE();
  const qs = new URLSearchParams(construireQueryMulti(mode));
  qs.set('scope', 'multi');
  qs.set('t', JETON);
  try {
    const es = new EventSource('./api/events?' + qs.toString());
    multiSseSource = es;
    multiSseKey = nextKey;
    es.onopen = () => {
      if (multiSseSource === es) multiSseActif = true;
    };
    es.addEventListener('multi', ev => {
      if (multiSseSource !== es) return;
      multiSseActif = true;
      try {
        const parsed = JSON.parse(ev.data);
        appliquerPayloadMulti(parsed);
      } catch {}
    });
    es.onerror = () => {
      if (multiSseSource !== es) return;
      multiSseActif = false;
      if (es.readyState === 2) {
        multiSseSource = null;
        multiSseKey = '';
      }
    };
  } catch {
    fermerFluxMultiSSE();
  }
}

async function sonderMultiMaintenant() {
  if (multiSondeEnCours || document.hidden || !peutMulti()) return false;
  multiSondeEnCours = true;
  let anyActive = false;
  try {
    const mode = vueMultiActive ? 'full' : (ongletActuel === 'studio' ? 'activity' : '');
    if (!mode) return false;
    try {
      const data = await api('multi-sync?' + construireQueryMulti(mode));
      anyActive = appliquerPayloadMulti(data);
    } catch {
      if (mode === 'full') {
        await Promise.allSettled(instancesConnues.map(async inst => {
          const st = obtenirEtatMulti(inst);
          const [mcpRes, sceneRes] = await Promise.allSettled([
            api(`mcp?port=${inst.port}&lite=1`),
            api(`scene?port=${inst.port}&depuis=${st.seq}&pre=1&arbre=${st.treeLoaded ? 0 : 1}`)
          ]);
          const recu = r => r.status === 'fulfilled' ? r.value : null;
          if (recevoirMulti(inst, recu(mcpRes), recu(sceneRes))) anyActive = true;
        }));
        rendreGrilleMulti(false);
        majStatutGlobalMulti();
        lancerAnimationsMultiEnAttente();
        if ($('#studio-seance-drawer') && !$('#studio-seance-drawer').hidden && typeof majTiroirSeance === 'function') {
          majTiroirSeance();
        }
      } else {
        const others = instancesConnues.filter(i => i.port !== instancePort);
        const activeNames = [];
        await Promise.allSettled(others.map(async inst => {
          const m = await api(`mcp?port=${inst.port}&lite=1`);
          if (m && Array.isArray(m.enCours) && m.enCours.length > 0) {
            activeNames.push(nomDossier(inst.dossier));
          }
        }));
        const dot = $('#studio-multi-dot');
        const btn = $('#studio-vue-multi');
        if (dot) dot.hidden = activeNames.length === 0;
        if (btn) btn.title = activeNames.length ? t('ui.studio.multi_other_active', { projects: activeNames.join(', ') }) : '';
      }
    }
  } finally {
    multiSondeEnCours = false;
  }
  return anyActive;
}

// ---- Running rebound-mcp ----
const li = (txt, cls) => Object.assign(document.createElement('li'), { textContent: txt, className: cls || '' });
function majPiluleTunnel(m) {
  const tpPill = $('#barre-tunnel-pill'), tpTxt = $('#barre-tunnel-txt');
  if (!tpPill || !tpTxt) return;
  if (dernierReseau && dernierReseau.enLigne === false) {
    tpPill.hidden = false;
    tpPill.disabled = true;
    tpPill.className = 'barre-statut-pill si-mcp err';
    tpTxt.textContent = t('ui.bar.network_offline');
    tpPill.title = t('ui.bar.network_offline');
    if (typeof ajusterModeInstancesBarre === 'function') ajusterModeInstancesBarre();
    return;
  }
  if (dernierReseau && dernierReseau.recuperation) {
    tpPill.hidden = false;
    tpPill.disabled = true;
    tpPill.className = 'barre-statut-pill si-mcp warn';
    tpTxt.textContent = t('ui.bar.tunnel_reconnecting');
    tpPill.title = t('ui.bar.tunnel_reconnecting');
    if (typeof ajusterModeInstancesBarre === 'function') ajusterModeInstancesBarre();
    return;
  }
  if (!m || !m.enMarche) {
    tpPill.hidden = true;
    return;
  }
  tpPill.hidden = false;
  const mode = String(m.tunnel || '').toLowerCase();
  const clickable = mode === 'funnel' || mode === 'cloudflare';
  const clickHint = mode === 'funnel'
    ? ` · ${t('ui.proj.reconnect_ts_title')}`
    : (mode === 'cloudflare' ? ` · ${t('ui.proj.reconnect_cf_title')}` : '');
  tpPill.disabled = !clickable;
  if (m.tunnelErreur) {
    tpPill.className = 'barre-statut-pill si-mcp err';
    tpTxt.textContent = t('ui.bar.tunnel_error');
    tpPill.title = m.tunnelErreur + clickHint;
  } else if (mode === 'none' || mode === 'local') {
    tpPill.className = 'barre-statut-pill si-mcp local';
    tpTxt.textContent = t('ui.bar.tunnel_local');
    tpPill.title = '';
  } else if (m.lien) {
    tpPill.className = 'barre-statut-pill si-mcp ok';
    tpTxt.textContent = m.tunnel ? `${m.tunnel}` : t('ui.bar.tunnel_ready');
    tpPill.title = (m.tunnel ? `${m.tunnel} — ${t('ui.bar.tunnel_ready')}` : t('ui.bar.tunnel_ready')) + clickHint;
  } else {
    tpPill.className = 'barre-statut-pill si-mcp warn';
    tpTxt.textContent = t('ui.bar.tunnel_pending');
    tpPill.title = t('ui.bar.tunnel_pending') + clickHint;
  }
  if (typeof ajusterModeInstancesBarre === 'function') ajusterModeInstancesBarre();
}
function majMenuProjets(m, insts) {
  const instBarre = $('#instances-barre'), instPop = $('#instances-menu-pop'), singleLbl = $('#inst-single-label'), countPill = $('#inst-count-pill');
  if (instBarre && instPop) {
    instBarre.hidden = insts.length === 0;
    instBarre.classList.toggle('travaille', !!(m.enCours && m.enCours.length > 0));
    const activeInst = insts.find(i => i.port === m.port) || (m.enMarche ? insts[0] : m);
    if (activeInst) {
      majIconeProjetEl($('#inst-active-ico'), activeInst.dossier);
      if ($('#inst-active-sb')) $('#inst-active-sb').hidden = !activeInst.sandbox;
    }
    if (singleLbl && activeInst) {
      singleLbl.textContent = nomDossier(activeInst.dossier) + (m.enMarche ? '' : ` · ${t('ui.perm.stopped')}`);
      singleLbl.title = activeInst.dossier;
    }
    if (countPill) {
      countPill.textContent = String(insts.length);
      countPill.hidden = insts.length <= 1;
    }
    const sigInst = insts.map(i => `${i.port}:${i.dossier}:${i.sandbox}:${i.port === m.port}:${i.hasCustomIcon ? 1 : 0}`).join('|') + '|' + instancePort + '|' + langue;
    if (instPop.dataset.sig !== sigInst) {
      instPop.dataset.sig = sigInst;
      const hdr = Object.assign(document.createElement('div'), {
        className: 'inst-menu-header',
        textContent: t('ui.bar.projects_menu_header', { count: insts.length })
      });
      const rows = insts.map(i => {
        const isCurrent = i.port === m.port;
        const row = Object.assign(document.createElement('div'), {
          className: 'inst-menu-row' + (isCurrent ? ' actif' : '')
        });
        const selBtn = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'inst-menu-select',
          role: 'menuitem',
          title: i.dossier
        });
        const dotEl = Object.assign(document.createElement('span'), { className: 'inst-dot' });
        const icoEl = creerIconeProjet(i.dossier, 'inst-menu-proj-ico', 16);
        const nameEl = Object.assign(document.createElement('span'), { className: 'inst-menu-name', textContent: nomDossier(i.dossier) });
        const portEl = Object.assign(document.createElement('span'), { className: 'inst-menu-port', textContent: `:${i.port}` });
        selBtn.append(dotEl, icoEl);
        if (i.sandbox) selBtn.append(Object.assign(document.createElement('span'), { className: 'inst-sb-badge', textContent: '🛡', 'aria-hidden': 'true' }));
        selBtn.append(nameEl, portEl);
        if (isCurrent) selBtn.append(Object.assign(document.createElement('span'), { className: 'inst-menu-check', textContent: '✓', 'aria-hidden': 'true' }));
        selBtn.addEventListener('click', () => {
          instPop.hidden = true;
          $('#btn-instances-menu')?.setAttribute('aria-expanded', 'false');
          if (i.port === instancePort) return;
          choisirProjet(i.port);
          sonder();
          sonderScene();
          if (ongletActuel === 'integrer' && typeof rendrePanneauIntegrer === 'function') rendrePanneauIntegrer();
        });
        const copyBtn = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'mini-btn mini-ico inst-menu-copy',
          textContent: '🔗',
          title: t('ui.bar.copy_this_link')
        });
        copyBtn.addEventListener('click', ev => {
          ev.stopPropagation();
          avecChargement(copyBtn, async () => {
            const r = await api('action', { nom: 'lien', port: i.port }).catch(e => ({ ok: false, message: e.message }));
            if (r.ok) animerCopie(copyBtn);
            toast(r.message, !r.ok);
          });
        });
        row.append(selBtn, copyBtn);
        return row;
      });
      instPop.replaceChildren(hdr, ...rows);
    }
    const instInline = $('#instances-inline');
    if (instInline && instInline.dataset.sig !== sigInst) {
      instInline.dataset.sig = sigInst;
      const pills = insts.map(i => {
        const isCurrent = i.port === m.port;
        const pill = Object.assign(document.createElement('div'), {
          className: 'inst-pill' + (isCurrent ? ' actif' : '')
        });
        const selBtn = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'inst-pill-main',
          title: i.dossier
        });
        const dotEl = Object.assign(document.createElement('span'), { className: 'inst-dot' });
        const icoEl = creerIconeProjet(i.dossier, 'inst-menu-proj-ico', 14);
        const nameEl = Object.assign(document.createElement('span'), { textContent: nomDossier(i.dossier) });
        selBtn.append(dotEl, icoEl);
        if (i.sandbox) selBtn.append(Object.assign(document.createElement('span'), { className: 'inst-sb-badge', textContent: '🛡', 'aria-hidden': 'true' }));
        selBtn.append(nameEl);
        selBtn.addEventListener('click', () => {
          if (i.port === instancePort) return;
          choisirProjet(i.port);
          sonder();
          sonderScene();
          if (ongletActuel === 'integrer' && typeof rendrePanneauIntegrer === 'function') rendrePanneauIntegrer();
        });
        const copyBtn = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'mini-btn mini-ico inst-pill-copy',
          textContent: '🔗',
          title: t('ui.bar.copy_this_link')
        });
        copyBtn.addEventListener('click', ev => {
          ev.stopPropagation();
          avecChargement(copyBtn, async () => {
            const r = await api('action', { nom: 'lien', port: i.port }).catch(e => ({ ok: false, message: e.message }));
            if (r.ok) animerCopie(copyBtn);
            toast(r.message, !r.ok);
          });
        });
        pill.append(selBtn, copyBtn);
        return pill;
      });
      if (!m.enMarche) pills.unshift(Object.assign(document.createElement('div'), { className: 'inst-pill actif', textContent: singleLbl ? singleLbl.textContent : '' }));
      instInline.replaceChildren(...pills);
    }
    if (typeof ajusterModeInstancesBarre === 'function') ajusterModeInstancesBarre();
  }
}
let toutEteint = false;   // nothing runs any more: the next project started is the one to show
function afficherMcp(m) {
  if (!m.enMarche && m.port) {
    // The same folder came back on another port: still the same project.
    const revenu = (m.instances || []).find(i => i.port !== m.port && i.dossier === m.dossier);
    if (revenu || (toutEteint && m.instances && m.instances.length)) {
      toutEteint = false;
      portArrete = 0;
      choisirProjet((revenu || m.instances[0]).port, { memoriser: false });
      sonder();
      sonderScene();
      return;
    }
    portArrete = m.port;
  } else portArrete = 0;
  toutEteint = !m.enMarche && !m.erreur && !(m.instances || []).length;
  dernierMcp = m;
  majBoutonRewind();
  if (m && m.readOnlyAuth) {
    readOnlyAuthMode = true;
    document.body.classList.add('embed-readonly');
  }
  document.body.dataset.mcp = m.enMarche ? 'oui' : 'non';
  majLibelleEtat();

  // Resolve ?project=<slug|name> automatically against running/permanent projects
  if (embedProjectPending) {
    const wanted = embedProjectPending.toLowerCase();
    const perms = m.permanentes || [];
    const instsAll = m.instances || [];
    const hitPerm = perms.find(p => (p.slug || '').toLowerCase() === wanted || nomDossier(p.dossier).toLowerCase() === wanted);
    const hitInst = instsAll.find(i => nomDossier(i.dossier).toLowerCase() === wanted || String(i.port) === wanted);
    const targetPort = (hitPerm && hitPerm.actif && hitPerm.port) || (hitInst && hitInst.port) || 0;
    if (targetPort && targetPort !== instancePort) {
      embedProjectPending = '';
      choisirProjet(targetPort, { memoriser: false });
      sonder();
      sonderScene();
      return;
    }
    if (targetPort === instancePort) embedProjectPending = '';
  }

  // Smart initial tab only on first load (no forced switch while managing projects or modular widgets)
  if (mcpEtaitEnMarche === null) {
    if (!URL_WIDGET && !URL_MODULES.length && !URL_TAB && !localStorage.getItem('onglet')) {
      ouvrirOnglet(m.enMarche ? 'studio' : 'lancer', false);
    }
  }
  mcpEtaitEnMarche = !!m.enMarche;
  if (typeof majEmbedMiniBar === 'function') majEmbedMiniBar(m);

  const badgeSeanceDot = $('#studio-seance-dot');
  const badgeProjets = $('#badge-projets');
  const sessPilules = $('#sessions-pilules');
  const insts = m.instances || [];
  if (badgeProjets) {
    badgeProjets.textContent = String(insts.length);
    badgeProjets.hidden = insts.length === 0;
  }
  enregistrerIconesCustom(m);
  if (m.enMarche && m.port) {
    enregistrerMetriquesProjet(m.port, m);
  }
  majCartePermanentes(m.permanentes || [], insts, m.port || 0);
  if (!m.enMarche) {
    majFaviconFenetre('');
    majIconeProjetEl($('#inst-active-ico'), '');
    if ($('#inst-active-sb')) $('#inst-active-sb').hidden = true;
    majIconeProjetEl($('#kpi-dossier-ico'), '');
    majIconeProjetEl($('#map-proj-ico'), '');
    if ($('#map-proj-fallback')) $('#map-proj-fallback').hidden = false;
    if (typeof majBoutonProjetActifReglages === 'function') majBoutonProjetActifReglages();
    evaluerAlertesBlocage(null);
    majMultiInstances(insts);
    arreterReflexion(false);
    $('#mcp-resume').textContent = m.erreur || t('ui.bar.mcp_stopped_hint');
    $('#mcp-resume').title = '';
    const btnCopyActive = $('#btn-inst-active-copy');
    if (btnCopyActive) {
      btnCopyActive.disabled = true;
      btnCopyActive.title = t('ui.link.not_ready');
    }
    if (badgeSeanceDot) badgeSeanceDot.hidden = true;
    $('#badge-studio').hidden = true;
    majPiluleTunnel(m);
    if ($('#barre-agents-pill')) $('#barre-agents-pill').hidden = true;
    majMenuProjets(m, insts);
    sessPilules.hidden = true;
    majPlanStudio(null);
    majConfortBadges(null);
    if (!vueMultiActive) majStatutLive(false);
    return;
  }

  // Top-bar active project dropdown: always visible on every tab, lists all active projects with quick MCP link copy
  if (m.port && m.port !== instancePort) { choisirProjet(m.port, { memoriser: false }); localStorage.setItem('instance_port', String(m.port)); }
  vueDossier = m.dossier || '';
  majFaviconFenetre(m.dossier || '');
  majMultiInstances(insts);
  majMenuProjets(m, insts);

  // Multi-session compact dropdown (Studio, single-line even with 10+ chats), live roster strip & Connected Sessions list
  const sessList = (m.sessions || []).filter(s => s.active > 0 || s.calls > 0 || s.title);
  syncSessionsMeta(sessList);
  sessPilules.hidden = sessList.length < 2;
  if (sessList.length >= 2) {
    if (sessionFiltre && !sessList.some(s => s.id === sessionFiltre)) sessionFiltre = '';
    const enCoursParSess = new Map();
    for (const a of (m.enCours || [])) {
      if (a.sessionId && !enCoursParSess.has(a.sessionId)) {
        enCoursParSess.set(a.sessionId, { outil: a.outil, cible: a.cible || '' });
      }
    }
    const sigS = sessList.map(s => `${s.id}:${infoSession(s.id)?.label || s.label}:${s.calls}:${s.active}:${s.lastTool || ''}:${s.lastTarget || ''}:${s.lastZone || ''}:${enCoursParSess.get(s.id)?.outil || ''}`).join('|') + '|' + sessionFiltre + '|' + langue;
    if (sessPilules.dataset.sig !== sigS) {
      const wasOpen = !!(sessPilules.querySelector('.sessions-menu-pop') && !sessPilules.querySelector('.sessions-menu-pop').hidden);
      sessPilules.dataset.sig = sigS;
      const activeMeta = sessionFiltre ? infoSession(sessionFiltre) : null;
      const trigger = Object.assign(document.createElement('button'), {
        type: 'button',
        className: 'btn-toggle sessions-menu-btn' + (sessionFiltre ? ' filtre-actif' : ''),
        title: t('ui.studio.session_title')
      });
      trigger.setAttribute('aria-expanded', String(wasOpen));
      trigger.setAttribute('aria-haspopup', 'true');
      if (activeMeta) {
        trigger.style.setProperty('--sess-c', activeMeta.couleur);
        trigger.innerHTML = `<span class="sess-dot"></span><span>${echappeHtml(activeMeta.label)}</span><span class="inst-caret" aria-hidden="true">▾</span>`;
      } else {
        trigger.innerHTML = `<span>${echappeHtml(t('ui.studio.agents_btn', { count: sessList.length }))}</span><span class="inst-caret" aria-hidden="true">▾</span>`;
      }
      const pop = Object.assign(document.createElement('div'), {
        className: 'sessions-menu-pop',
        hidden: !wasOpen
      });
      trigger.addEventListener('click', ev => {
        ev.stopPropagation();
        const open = !pop.hidden;
        fermerTousMenus('agents');
        pop.hidden = open;
        trigger.setAttribute('aria-expanded', String(!open));
        if (!open) positionnerPopover(pop, trigger);
      });
      const bAll = Object.assign(document.createElement('button'), {
        type: 'button',
        className: 'sess-pill',
        textContent: t('ui.studio.all_sessions', { count: sessList.length })
      });
      bAll.setAttribute('aria-pressed', String(!sessionFiltre));
      bAll.addEventListener('click', () => {
        pop.hidden = true;
        trigger.setAttribute('aria-expanded', 'false');
        if (!sessionFiltre) return;
        sessionFiltre = '';
        resetVueStudio();
        sonder();
        sonderScene();
      });
      pop.append(bAll, ...sessList.map(s => {
        const meta = infoSession(s.id);
        const live = enCoursParSess.get(s.id) || null;
        const liveTool = (live && live.outil) || s.activeTool || '';
        const liveTarget = (live && live.cible) || s.activeTarget || '';
        const z = s.lastZone || meta.lastZone || 'project';
        const zTag = z !== 'project' ? `<span class="sess-zone-tag">${echappeHtml(z)}</span>` : '';
        const rowWrap = document.createElement('div');
        rowWrap.className = 'sess-pop-row';
        const b = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'sess-pill' + ((s.active || liveTool) ? ' actif' : ''),
          title: `${s.client || 'MCP'} · ${t('ui.studio.calls_count', { count: s.calls })} · ${t('ui.studio.chat_rename_title')}`
        });
        b.style.setProperty('--sess-c', meta.couleur);
        b.setAttribute('aria-pressed', String(sessionFiltre === s.id));
        const actDetail = liveTool
          ? `· ${liveTool}${liveTarget ? ' ' + liveTarget : ''}`
          : (s.lastTool ? `· ${s.lastTool}${s.lastTarget ? ' ' + s.lastTarget : ''}` : `(${Number(s.calls) || 0})`);
        b.innerHTML = `<span class="sess-dot"></span><span class="sess-pill-name">${echappeHtml(meta.label)}</span>${zTag}<span class="sess-pill-act">${echappeHtml(actDetail)}</span>`;
        b.addEventListener('click', () => {
          pop.hidden = true;
          trigger.setAttribute('aria-expanded', 'false');
          sessionFiltre = sessionFiltre === s.id ? '' : s.id;
          resetVueStudio();
          sonder();
          sonderScene();
        });
        b.addEventListener('dblclick', ev => {
          ev.stopPropagation();
          ouvrirRenommageSession(s.id);
        });
        const bRen = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'mini-btn mini-ico sess-pop-rename',
          textContent: '✎',
          title: t('ui.studio.session_rename_btn')
        });
        bRen.addEventListener('click', ev => {
          ev.stopPropagation();
          ouvrirRenommageSession(s.id);
        });
        rowWrap.append(b, bRen);
        return rowWrap;
      }));
      remplacerEnGardantFocus(sessPilules, [trigger, pop]);
      if (wasOpen) positionnerPopover(pop, trigger);
    }
  } else if (sessionFiltre) {
    sessionFiltre = '';
  }
  majBandeauSessionsStudio(sessList, m.enCours || []);
  if (!vueMultiActive) majSessionsSeance(sessList);
  // Keep topbar multi-session pill synchronized even when sessions are idle between turns
  if (!vueMultiActive) {
    const idsActifsNow = [...new Set([
      ...(m.enCours || []).map(a => a.sessionId).filter(Boolean),
      ...sessList.filter(s => s.active > 0).map(s => s.id)
    ])];
    majStatutLive(idsActifsNow.length > 0 || (m.enCours || []).length > 0, idsActifsNow);
  }
  majConfortBadges(m);

  $('#mcp-resume').textContent = t('ui.bar.mcp_summary', { folder: nomDossier(m.dossier), calls: m.appels, min: m.minutes });
  $('#mcp-resume').title = m.dossier;
  const lienOk = m.lienValide !== undefined ? !!m.lienValide : !!m.lien;
  const btnCopyActive = $('#btn-inst-active-copy');
  if (btnCopyActive) {
    btnCopyActive.disabled = !lienOk;
    btnCopyActive.title = lienOk
      ? t('ui.bar.copy_link_folder', { folder: nomDossier(m.dossier) })
      : (m.tunnelErreur || t('ui.link.not_ready'));
  }
  if (badgeSeanceDot) {
    const hasSpecial = !!m.lectureSeule || (!m.sandbox && !!m.shell) || !!m.horsDossier || !!m.reseauLocal || (m.autoApproveRequests && m.autoApproveRequests !== 'off') || (m.taches && m.taches.length > 0);
    const hasWarn = (!m.sandbox && !!m.shell) || !!m.horsDossier || (m.autoApproveRequests === 'session') || Number(m.erreurs) > 0;
    badgeSeanceDot.hidden = !hasSpecial && !hasWarn;
    badgeSeanceDot.classList.toggle('warn', hasWarn);
  }

  // Session KPIs & Minimap project folder icon
  majIconeProjetEl($('#map-proj-ico'), m.dossier || '');
  if ($('#map-proj-fallback')) $('#map-proj-fallback').hidden = !!m.dossier;
  if (typeof majBoutonProjetActifReglages === 'function') majBoutonProjetActifReglages();
  majPiluleTunnel(m);
  majTiroirSeance();
  const activeChangesCount = nbChangementsActifs(m);
  if ($('#changements-compte')) $('#changements-compte').textContent = String(activeChangesCount);
  if ($('#btn-annuler-tout')) {
    $('#btn-annuler-tout').hidden = activeChangesCount < 2;
    $('#btn-annuler-tout').dataset.count = String(activeChangesCount);
  }
  if ($('#insp-chg-bar')) {
    $('#insp-chg-bar').hidden = activeChangesCount < 2;
  }
  majTitreFenetre();
  majPlanStudio(m.plan);
  evaluerAlertesBlocage(m);

  const ulChg = $('#mcp-changements');
  if (ulChg) {
    const sigChg = m.changements.map(c => `${c.id}:${c.annule ? 1 : 0}:${c.heure}:${c.resume}`).join('|') + '|' + langue;
    if (ulChg.dataset.sig !== sigChg) {
      ulChg.dataset.sig = sigChg;
      ulChg.replaceChildren(...(m.changements.length ? m.changements.map(c => {
        const l = li('', c.annule ? 'doux' : '');
        const sp = Object.assign(document.createElement('span'), { textContent: `${c.heure} #${c.id} ${c.resume}${c.annule ? t('ui.session.undone') : ''}` });
        l.append(sp);
        if (!c.annule) {
          const b = Object.assign(document.createElement('button'), { type: 'button', textContent: t('ui.session.undo') });
          b.addEventListener('click', () => confirmerAction(t('ui.confirm.undo_change', { id: c.id }), () => avecChargement(b, async () => {
            const r = await api('mcp-annuler', { id: c.id, port: instancePort }).catch(e => ({ ok: false, message: e.message }));
            toast(r.message, !r.ok); await sonder();
          })));
          l.append(b);
        }
        return l;
      }) : [li(t('ui.session.none_yet'), 'doux')]));
    }
  }

  afficherDirect(m);
  afficherAppelsFiltres(m.derniers || []);
}

function majTiroirSeance() {
  const isMulti = !!(vueMultiActive && peutMulti());
  const targetPort = portCibleSeance();
  const multiBar = $('#seance-multi-bar');
  const chipsCont = $('#seance-multi-chips');
  if (multiBar) multiBar.hidden = !isMulti;
  if (isMulti && chipsCont) {
    const ordered = ordreVisiblesMulti(instancesConnues);
    const chipSig = ordered.map(inst => {
      const st = multiStates.get(inst.port);
      const act = st && st.mcp && Array.isArray(st.mcp.enCours) && st.mcp.enCours.length > 0 ? 1 : 0;
      const err = st && st.mcp && st.mcp.tunnelErreur ? 1 : 0;
      return `${inst.port}:${inst.dossier}:${act}:${err}:${inst.port === targetPort ? 1 : 0}`;
    }).join('|') + '|' + langue;
    if (chipsCont.dataset.sig !== chipSig) {
      chipsCont.dataset.sig = chipSig;
      chipsCont.replaceChildren(...ordered.map(inst => {
        const st = multiStates.get(inst.port);
        const act = st && st.mcp && Array.isArray(st.mcp.enCours) && st.mcp.enCours.length > 0;
        const err = st && st.mcp && st.mcp.tunnelErreur;
        const selected = inst.port === targetPort;
        const btn = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'seance-target-chip',
          title: `${nomDossier(inst.dossier)} (:${inst.port}) — ${inst.dossier || ''}`
        });
        btn.setAttribute('role', 'tab');
        btn.setAttribute('aria-selected', String(selected));
        btn.dataset.targetPort = String(inst.port);
        const dot = Object.assign(document.createElement('span'), {
          className: 'seance-chip-dot' + (act ? ' actif' : (err ? ' err' : ''))
        });
        const ico = creerIconeProjet(inst.dossier, 'seance-chip-ico', 14);
        const nom = Object.assign(document.createElement('span'), {
          className: 'seance-chip-nom',
          textContent: nomDossier(inst.dossier)
        });
        const prt = Object.assign(document.createElement('span'), {
          className: 'seance-chip-port',
          textContent: `:${inst.port}`
        });
        btn.append(dot, ico, nom, prt);
        btn.addEventListener('click', () => selectionnerCibleSeanceMulti(inst.port));
        return btn;
      }));
    }
    const copyAllBtn = $('#kpi-copier-tous-liens');
    if (copyAllBtn) {
      const anyLink = instancesConnues.some(inst => {
        const st = multiStates.get(inst.port);
        const sm = (st && st.mcp) || (dernierMcp && dernierMcp.port === inst.port ? dernierMcp : null);
        return sm && (sm.lienValide !== undefined ? !!sm.lienValide : !!sm.lien) && !!sm.lien;
      });
      copyAllBtn.disabled = !anyLink;
    }
  }

  const m = obtenirMcpSeance();
  if (!m) return;
  const folderName = nomDossier(m.dossier);
  const lienOk = m.lienValide !== undefined ? !!m.lienValide : !!m.lien;
  const sessList = Array.isArray(m.sessions) ? m.sessions : [];
  const tachesList = Array.isArray(m.taches) ? m.taches : [];

  majIconeProjetEl($('#kpi-dossier-ico'), m.dossier || '');
  if ($('#kpi-dossier')) {
    $('#kpi-dossier').textContent = folderName;
    $('#kpi-dossier').title = m.dossier || '';
  }
  if ($('#kpi-mode')) {
    const modeTxt = m.sandbox
      ? `🛡 ${t('ui.launch.mode_sandbox')}${m.sandboxEngine ? ` (${m.sandboxEngine})` : ''}`
      : `📁 ${t('ui.launch.mode_server')}`;
    $('#kpi-mode').textContent = m.port ? `${modeTxt} · :${m.port}` : modeTxt;
  }
  if ($('#kpi-tunnel')) {
    $('#kpi-tunnel').textContent = (m.tunnel || '-') + (m.tunnelErreur ? t('ui.session.tunnel_error', { err: m.tunnelErreur }) : '');
  }
  if ($('#kpi-lien')) {
    $('#kpi-lien').textContent = lienOk ? t('ui.session.link_ready') : t('ui.session.link_pending');
  }
  const btnCopy = $('#kpi-copier-lien');
  if (btnCopy) {
    btnCopy.hidden = !lienOk;
    btnCopy.disabled = !lienOk;
    btnCopy.dataset.targetPort = String(m.port || targetPort || '');
    btnCopy.dataset.copyUrl = (lienOk && m.lien) ? String(m.lien) : '';
    btnCopy.textContent = t('ui.session.copy_link_proj', { folder: folderName });
    btnCopy.title = (lienOk && m.lien)
      ? t('ui.session.copy_link_proj_title', { folder: folderName, url: m.lien })
      : (m.tunnelErreur || t('ui.link.not_ready'));
  }
  const kpiTunnelCarte = $('#kpi-carte-tunnel');
  if (kpiTunnelCarte) {
    kpiTunnelCarte.classList.toggle('kpi-err', !!m.tunnelErreur);
    kpiTunnelCarte.classList.toggle('kpi-ok', !m.tunnelErreur && lienOk);
    kpiTunnelCarte.classList.toggle('kpi-warn', !m.tunnelErreur && !lienOk);
  }
  if ($('#kpi-duree')) $('#kpi-duree').textContent = `${Number(m.minutes) || 0} min`;
  if ($('#kpi-appels')) $('#kpi-appels').textContent = String(Number(m.appels) || 0);
  if ($('#kpi-erreurs')) {
    $('#kpi-erreurs').textContent = t('ui.session.kpi_errors', { count: Number(m.erreurs) || 0 });
    $('#kpi-erreurs').classList.toggle('err', Number(m.erreurs) > 0);
  }
  const rTrack = $('#kpi-ratio-track'), rOk = $('#kpi-ratio-ok'), rErr = $('#kpi-ratio-err');
  if (rTrack && rOk && rErr) {
    const totalCalls = Number(m.appels) || 0;
    const totalErrs = Math.min(totalCalls, Number(m.erreurs) || 0);
    rTrack.hidden = totalCalls === 0;
    if (totalCalls > 0) {
      const okPct = ((totalCalls - totalErrs) / totalCalls) * 100;
      const errPct = 100 - okPct;
      rOk.style.width = okPct.toFixed(1) + '%';
      rErr.style.width = errPct.toFixed(1) + '%';
      rTrack.title = t('ui.session.ratio_ok', { pct: Math.round(okPct) });
    }
  }

  const permsTitle = $('#seance-perms-titre');
  if (permsTitle) {
    permsTitle.textContent = isMulti
      ? t('ui.session.perms_for_proj', { folder: folderName })
      : t('ui.session.permissions');
  }
  const etats = { readOnly: !!m.lectureSeule, disableShell: !m.shell, skipJail: !!m.horsDossier, allowPrivateNetwork: !!m.reseauLocal, worktreeIsolation: !!m.worktreeIsolation };
  for (const c of document.querySelectorAll('input[data-mcp]')) {
    if (document.activeElement !== c) c.checked = c.dataset.inverse ? !etats[c.dataset.mcp] : etats[c.dataset.mcp];
  }
  if ($('#ligne-lecture')) $('#ligne-lecture').classList.toggle('actif', !!m.lectureSeule);
  if ($('#ligne-shell')) $('#ligne-shell').classList.toggle('actif', !m.sandbox && !!m.shell);
  if ($('#mcp-shell')) $('#mcp-shell').disabled = !!m.sandbox;
  if ($('#ligne-hors')) {
    $('#ligne-hors').hidden = !!m.sandbox;
    $('#ligne-hors').classList.toggle('actif', !!m.horsDossier);
  }
  if ($('#ligne-reseau')) $('#ligne-reseau').classList.toggle('actif', !!m.reseauLocal);
  if ($('#ligne-worktree')) $('#ligne-worktree').classList.toggle('actif', !!m.worktreeIsolation);
  const selBudget = $('#mcp-budget');
  if (selBudget && document.activeElement !== selBudget && Number(m.budgetAppelMs) > 0) {
    const bVal = String(m.budgetAppelMs);
    if (![...selBudget.options].some(o => o.value === bVal)) {
      selBudget.add(new Option(`${Math.round(Number(m.budgetAppelMs) / 1000)} s`, bVal));
    }
    selBudget.value = bVal;
  }
  const aaMode = (m && m.autoApproveRequests) || 'off';
  const selAa = $('#mcp-auto-approve');
  if (selAa && document.activeElement !== selAa) selAa.value = aaMode;
  for (const btn of document.querySelectorAll('#mcp-auto-approve-seg [data-aa-mode]')) {
    btn.setAttribute('aria-pressed', String(btn.dataset.aaMode === aaMode));
  }
  const aaDesc = $('#mcp-auto-approve-desc');
  if (aaDesc) {
    const k = aaMode === 'session' ? 'cfg.auto_approve.session' : (aaMode === 'safe' ? 'cfg.auto_approve.safe' : 'cfg.auto_approve.off');
    aaDesc.textContent = t(k);
  }
  if ($('#ligne-auto-approve')) {
    $('#ligne-auto-approve').classList.toggle('actif', aaMode !== 'off');
    $('#ligne-auto-approve').classList.toggle('ligne-warn', aaMode === 'session');
    $('#ligne-auto-approve').classList.toggle('ligne-info', aaMode !== 'session');
  }
  if ($('#taches-compte')) $('#taches-compte').textContent = String(tachesList.length);
  if ($('#sessions-compte')) $('#sessions-compte').textContent = String(sessList.length);

  const ulTaches = $('#mcp-taches');
  const jobPort = m.port || targetPort;
  const sigTaches = `${jobPort}|` + tachesList.map(j => `${j.id}:${j.commande}`).join('|') + '|' + langue;
  if (ulTaches && ulTaches.dataset.sig !== sigTaches) {
    ulTaches.dataset.sig = sigTaches;
    ulTaches.replaceChildren(...(tachesList.length ? tachesList.map(job => {
      const l = li(''); const sp = Object.assign(document.createElement('span'), { textContent: job.commande });
      const b = Object.assign(document.createElement('button'), { type: 'button', textContent: t('ui.session.stop_job') });
      b.addEventListener('click', () => confirmerAction(t('ui.confirm.stop_job', { cmd: job.commande }), () => avecChargement(b, async () => {
        const r = await api('mcp-arreter', { id: job.id, port: jobPort }).catch(e => ({ ok: false, message: e.message }));
        toast(r.message, !r.ok);
        await rafraichirCibleSeance(jobPort);
      })));
      l.append(sp, b); return l;
    }) : [li(t('ui.session.none'), 'doux')]));
  }
  if (isMulti && typeof majSessionsSeance === 'function') majSessionsSeance(sessList);
}

async function rafraichirCibleSeance(port) {
  const p = Number(port) || portCibleSeance();
  if (vueMultiActive && p) {
    const fresh = await api(`mcp?port=${encodeURIComponent(p)}&lite=1`).catch(() => null);
    const st = multiStates.get(p);
    if (st && fresh && fresh.enMarche) {
      st.mcp = fresh;
      majTuileMulti(st, false);
    }
    majTiroirSeance();
    if (p === instancePort) await sonder();
    return;
  }
  await sonder();
}
function afficherAppelsFiltres(liste) {
  const ul = $('#mcp-appels');
  const q = ($('#filtre-appels') && $('#filtre-appels').value || '').trim().toLowerCase();
  const filtres = liste.filter(a => {
    if (filtreAppelsMode === 'errors' && a.ok) return false;
    if (filtreAppelsMode === 'read' && categorieOutil(a.outil) !== 'read') return false;
    if (filtreAppelsMode === 'write' && categorieOutil(a.outil) !== 'write') return false;
    if (q && !`${a.outil} ${a.cible || ''}`.toLowerCase().includes(q)) return false;
    return true;
  });
  if ($('#appels-compte')) $('#appels-compte').textContent = filtres.length === liste.length ? String(liste.length) : `${filtres.length}/${liste.length}`;
  const sig = filtres.map(a => `${a.id ?? ''}:${a.heure}:${a.outil}:${a.cible || ''}:${a.ok ? 1 : 0}:${a.ms}:${a.sessionId || ''}:${appelsOuverts.has(String(a.id ?? a.heure + a.outil)) ? 1 : 0}`).join('|') + '|' + langue + '|' + filtreAppelsMode;
  if (ul.dataset.sig === sig) return;
  ul.dataset.sig = sig;
  const scrollY = ul.scrollTop;
  ul.replaceChildren(...(filtres.length ? filtres.map(a => {
    const callKey = String(a.id ?? `${a.heure}:${a.outil}:${a.cible || ''}`);
    const estOuvert = appelsOuverts.has(callKey);
    const l = li('', 'appel-item' + (a.ok ? '' : ' refuse'));
    const row = Object.assign(document.createElement('div'), { className: 'appel-resume' });
    const st = Object.assign(document.createElement('span'), { className: a.ok ? 'appel-ok' : 'appel-ko', textContent: a.ok ? '✓' : '✗' });
    const h = Object.assign(document.createElement('span'), { className: 'doux', textContent: a.heure });
    const nm = Object.assign(document.createElement('span'), { textContent: a.outil + (a.cible ? ' · ' + a.cible : '') });
    const ms = Object.assign(document.createElement('span'), { className: 'appel-ms', textContent: `${a.ms} ms` });
    if (a.sessionId && sessionMetaMap.size >= 2) { const s = infoSession(a.sessionId); const sp = Object.assign(document.createElement('span'), { className: 'sess-tag', textContent: badgeSessionCourt(s), title: s.label }); sp.style.setProperty('--sess-c', s.couleur); row.append(sp); }
    row.append(st, h, nm, ms);
    l.append(row);
    const det = Object.assign(document.createElement('pre'), { className: 'appel-detail', hidden: !estOuvert });
    det.textContent = `${a.outil}${a.cible ? '\n' + a.cible : ''}\n${a.ok ? 'OK' : 'ERROR'} · ${a.ms} ms · ${a.heure}${a.sessionId ? ' · ' + (infoSession(a.sessionId)?.label || a.sessionId) : ''}`;
    l.append(det);
    l.addEventListener('click', () => {
      if (appelsOuverts.has(callKey)) appelsOuverts.delete(callKey);
      else {
        appelsOuverts.add(callKey);
        if (appelsOuverts.size > 200) appelsOuverts.delete(appelsOuverts.values().next().value);
      }
      det.hidden = !appelsOuverts.has(callKey);
    });
    return l;
  }) : [li(t('ui.session.none_yet'), 'doux')]));
  ul.scrollTop = scrollY;
}
function slugifierDossier(chemin) {
  return nomDossier(chemin)
    .normalize('NFD').replace(/[\u0300-\u036f]/g, '')
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 40);
}
const PROJ_TRIS = ['manuel', 'actif', 'recent', 'nom-asc', 'nom-desc', 'port', 'alertes', 'ajout'];
const PROJ_VUES = ['confort', 'compact', 'liste'];
const PROJ_COLS = ['auto', '2', '3', '4'];
const PROJ_REGLES_DEF = {
  showPath: true,
  showUrl: true,
  showMetrics: true,
  groupByState: false,
  hideStopped: false,
  pinsFirst: true
};
let projEtatFiltre = 'tous';
let projTri = PROJ_TRIS.includes(localStorage.getItem('proj_tri')) ? localStorage.getItem('proj_tri') : 'actif';
let projVue = PROJ_VUES.includes(localStorage.getItem('proj_vue')) ? localStorage.getItem('proj_vue') : 'confort';
let projCols = PROJ_COLS.includes(localStorage.getItem('proj_cols')) ? localStorage.getItem('proj_cols') : 'auto';
let projOrdre = (() => {
  try {
    const arr = JSON.parse(localStorage.getItem('proj_ordre') || '[]');
    return Array.isArray(arr) ? arr.filter(x => typeof x === 'string' && x) : [];
  } catch { return []; }
})();
let projRegles = (() => {
  try {
    const raw = JSON.parse(localStorage.getItem('proj_regles') || '{}');
    const out = { ...PROJ_REGLES_DEF };
    if (raw && typeof raw === 'object') {
      for (const k of Object.keys(PROJ_REGLES_DEF)) {
        if (typeof raw[k] === 'boolean') out[k] = raw[k];
      }
    }
    return out;
  } catch { return { ...PROJ_REGLES_DEF }; }
})();
let projDragKey = '';
const projMetricsParPort = new Map();
let ajoutProjetTouched = false;

function sauverProjOrdre() {
  localStorage.setItem('proj_ordre', JSON.stringify(projOrdre));
}
function sauverProjRegles() {
  localStorage.setItem('proj_regles', JSON.stringify(projRegles));
}
function enregistrerMetriquesProjet(port, mcpData) {
  if (!port || !mcpData) return;
  const prev = projMetricsParPort.get(port) || { calls: 0, errors: 0, lastActivityTs: 0 };
  const calls = Number(mcpData.appels || 0);
  const errors = Number(mcpData.erreurs || 0);
  let lastTs = prev.lastActivityTs || 0;
  if (Array.isArray(mcpData.derniers) && mcpData.derniers.length > 0) {
    const ts = Date.parse(mcpData.derniers[0].ts || '');
    if (Number.isFinite(ts) && ts > lastTs) lastTs = ts;
  }
  if (calls > prev.calls && lastTs === prev.lastActivityTs) {
    lastTs = Date.now();
  }
  projMetricsParPort.set(port, { calls, errors, lastActivityTs: lastTs });
}
function obtenirMetriquesProjet(port) {
  const fromMap = projMetricsParPort.get(port);
  const st = typeof multiStates !== 'undefined' ? multiStates.get(port) : null;
  const fromMulti = st && st.mcp ? {
    calls: Number(st.mcp.appels || 0),
    errors: Number(st.mcp.erreurs || 0),
    lastActivityTs: (Array.isArray(st.mcp.derniers) && st.mcp.derniers[0]?.ts ? (Date.parse(st.mcp.derniers[0].ts) || 0) : 0)
  } : null;
  if (!fromMap && !fromMulti) return { calls: 0, errors: 0, lastActivityTs: 0 };
  return {
    calls: Math.max(fromMap?.calls || 0, fromMulti?.calls || 0),
    errors: Math.max(fromMap?.errors || 0, fromMulti?.errors || 0),
    lastActivityTs: Math.max(fromMap?.lastActivityTs || 0, fromMulti?.lastActivityTs || 0)
  };
}
function appliquerProjLayoutUI() {
  const cont = $('#liste-permanentes');
  if (cont) {
    cont.dataset.projVue = projVue;
    cont.dataset.projCols = projVue === 'liste' ? '1' : projCols;
  }
  const vueWrap = $('#vue-projets');
  if (vueWrap) {
    for (const b of vueWrap.querySelectorAll('[data-proj-vue]')) {
      b.setAttribute('aria-pressed', String(b.dataset.projVue === projVue));
    }
  }
  const colsSel = $('#cols-projets');
  if (colsSel) {
    colsSel.value = projCols;
    colsSel.hidden = projVue === 'liste';
  }
  const pop = $('#proj-regles-pop');
  if (pop) {
    for (const cb of pop.querySelectorAll('[data-proj-rule]')) {
      const k = cb.dataset.projRule;
      if (k in projRegles) cb.checked = !!projRegles[k];
    }
  }
  let diffCount = 0;
  for (const k of Object.keys(PROJ_REGLES_DEF)) {
    if (projRegles[k] !== PROJ_REGLES_DEF[k]) diffCount++;
  }
  const badge = $('#proj-regles-badge');
  if (badge) {
    badge.textContent = String(diffCount);
    badge.hidden = diffCount === 0;
  }
  const btnOrderReset = $('#btn-proj-order-reset');
  if (btnOrderReset) {
    btnOrderReset.hidden = projOrdre.length === 0;
  }
}
function reordonnerProjets(fromKey, toKey, placeAfter, allKeys) {
  if (!fromKey || !toKey || fromKey === toKey) return;
  const base = Array.isArray(allKeys) && allKeys.length ? [...allKeys] : [...projOrdre];
  for (const k of projOrdre) {
    if (!base.includes(k)) base.push(k);
  }
  const fromIdx = base.indexOf(fromKey);
  if (fromIdx < 0) return;
  base.splice(fromIdx, 1);
  let toIdx = base.indexOf(toKey);
  if (toIdx < 0) {
    base.push(fromKey);
  } else {
    if (placeAfter) toIdx += 1;
    base.splice(toIdx, 0, fromKey);
  }
  projOrdre = base;
  sauverProjOrdre();
  if (projTri !== 'manuel') {
    projTri = 'manuel';
    localStorage.setItem('proj_tri', projTri);
    sauverPrefs({ projectsSort: projTri });
    if ($('#tri-projets')) $('#tri-projets').value = projTri;
  }
  appliquerProjLayoutUI();
  if (dernierMcp) majCartePermanentes(dernierMcp.permanentes || [], dernierMcp.instances || [], dernierMcp.port || 0);
}
function deplacerProjetDirection(key, delta, visibleKeys) {
  const idx = visibleKeys.indexOf(key);
  if (idx < 0) return;
  const targetIdx = idx + delta;
  if (targetIdx < 0 || targetIdx >= visibleKeys.length) return;
  reordonnerProjets(key, visibleKeys[targetIdx], delta > 0, visibleKeys);
}
function ouvrirAjoutProjet(ouvert = true, focusChamp = true) {
  const box = $('#carte-ajout-projet');
  const btn = $('#btn-toggle-ajout-projet');
  if (!box) return;
  box.hidden = !ouvert;
  btn?.setAttribute('aria-expanded', String(!!ouvert));
  if (ouvert && focusChamp) {
    requestAnimationFrame(() => $('#perm-dos')?.focus({ preventScroll: true }));
  }
}
const normPath = s => String(s || '').trim().replace(/[\\/]+$/, '').toLowerCase();

function majCartePermanentes(perms, insts = [], actifPort = 0) {
  const cont = $('#liste-permanentes'), cpt = $('#permanentes-compte');
  const actifsPill = $('#projets-actifs-pill'), btnMulti = $('#btn-proj-multi');
  const filtreEtatEl = $('#filtre-projets-etat'), triEl = $('#tri-projets');
  const btnAll = $('#btn-perm-all'), btnStopAll = $('#btn-perm-stop-all'), filtreEl = $('#filtre-projets');
  if (!cont) return;
  const sandboxCanStart = !(dernierEtat && dernierEtat.boutons && dernierEtat.boutons.allumer === false);

  // Merge permanent projects with live running instances (sandbox or temporary CLI servers) into one unified list.
  const favNormSet = new Set(favorisDossiers.map(normPath));
  const usedInstPorts = new Set();
  const entries = perms.map((p, idx) => {
    const matchInst = insts.find(i => i.port === p.port) || insts.find(i => normPath(i.dossier) === normPath(p.dossier));
    if (matchInst) usedInstPorts.add(matchInst.port);
    const actif = p.actif || !!matchInst;
    const isSandbox = !!(matchInst && matchInst.sandbox);
    const activePort = matchInst ? matchInst.port : p.port;
    const met = obtenirMetriquesProjet(activePort);
    const tunnelOk = isSandbox ? true : (p.tunnelOk !== false);
    const alertScore = (actif && !tunnelOk ? 1000 : 0) + (met.errors > 0 ? 100 + met.errors : 0);
    return {
      key: `perm:${p.id}`,
      orderIdx: idx,
      isPerm: true,
      id: p.id,
      slug: p.slug,
      dossier: p.dossier,
      port: activePort,
      autostart: !!p.autostart,
      actif,
      isSandbox,
      isSelected: actif && activePort === actifPort,
      tunnelOk,
      tunnelRepairing: isSandbox ? false : !!p.tunnelRepairing,
      linkReady: isSandbox
        ? (dernierMcp && dernierMcp.port === activePort ? !!dernierMcp.lienValide : actif)
        : (p.linkReady !== undefined ? !!p.linkReady : (actif && p.tunnelOk !== false)),
      lienApercu: p.lienApercu || `/${p.slug}/mcp/•••`,
      overrideCount: Number(p.overrideCount || 0),
      overrideBadges: Array.isArray(p.overrideBadges) ? p.overrideBadges : [],
      gitBranch: p.gitBranch || (matchInst && matchInst.gitBranch) || '',
      hasCustomIcon: Boolean(p.hasCustomIcon || (matchInst && matchInst.hasCustomIcon) || aIconeCustomDossier(p.dossier)),
      estFav: favNormSet.has(normPath(p.dossier)),
      calls: met.calls,
      errors: met.errors,
      lastActivityTs: met.lastActivityTs,
      alertScore,
    };
  });
  for (const i of insts) {
    if (usedInstPorts.has(i.port)) continue;
    const met = obtenirMetriquesProjet(i.port);
    const alertScore = met.errors > 0 ? 100 + met.errors : 0;
    entries.push({
      key: `inst:${i.port}`,
      orderIdx: entries.length,
      isPerm: false,
      id: '',
      slug: '',
      dossier: i.dossier,
      port: i.port,
      autostart: false,
      actif: true,
      isSandbox: !!i.sandbox,
      isSelected: i.port === actifPort,
      tunnelOk: true,
      tunnelRepairing: false,
      linkReady: (dernierMcp && dernierMcp.port === i.port) ? !!dernierMcp.lienValide : true,
      lienApercu: '',
      overrideCount: Number(i.overrideCount || 0),
      overrideBadges: Array.isArray(i.overrideBadges) ? i.overrideBadges : [],
      gitBranch: i.gitBranch || '',
      hasCustomIcon: Boolean(i.hasCustomIcon || aIconeCustomDossier(i.dossier)),
      estFav: favNormSet.has(normPath(i.dossier)),
      calls: met.calls,
      errors: met.errors,
      lastActivityTs: met.lastActivityTs,
      alertScore,
    });
  }
  const manualIndexMap = new Map(projOrdre.map((k, i) => [k, i]));
  const cmpNom = (a, b) => nomDossier(a.dossier).localeCompare(nomDossier(b.dossier), undefined, { sensitivity: 'base', numeric: true });
  entries.sort((a, b) => {
    if (projRegles.pinsFirst && a.estFav !== b.estFav) {
      return Number(b.estFav) - Number(a.estFav);
    }
    if (projTri === 'manuel') {
      const ia = manualIndexMap.has(a.key) ? manualIndexMap.get(a.key) : (10000 + a.orderIdx);
      const ib = manualIndexMap.has(b.key) ? manualIndexMap.get(b.key) : (10000 + b.orderIdx);
      return (ia - ib) || (a.orderIdx - b.orderIdx);
    }
    if (projTri === 'recent') {
      return (b.lastActivityTs - a.lastActivityTs) || (b.calls - a.calls) || (Number(b.actif) - Number(a.actif)) || cmpNom(a, b);
    }
    if (projTri === 'alertes') {
      return (b.alertScore - a.alertScore) || (Number(b.actif) - Number(a.actif)) || cmpNom(a, b);
    }
    if (projTri === 'nom-asc') return cmpNom(a, b) || (a.port - b.port);
    if (projTri === 'nom-desc') return cmpNom(b, a) || (a.port - b.port);
    if (projTri === 'port') return (a.port - b.port) || cmpNom(a, b);
    if (projTri === 'ajout') return a.orderIdx - b.orderIdx;
    return (Number(b.actif) - Number(a.actif)) || cmpNom(a, b);
  });

  // Populate quick-start project buttons inside Studio & Session empty states
  const stoppedPerms = perms.filter(p => !p.actif).slice(0, 4);
  const quickSig = stoppedPerms.map(p => `${p.id}:${p.slug}:${p.dossier}`).join('|') + '|' + langue;
  for (const wrap of document.querySelectorAll('[data-vide-quick]')) {
    const listEl = wrap.querySelector('.vide-quick-list');
    if (!listEl) continue;
    wrap.hidden = stoppedPerms.length === 0;
    if (listEl.dataset.sig === quickSig) continue;
    listEl.dataset.sig = quickSig;
    listEl.replaceChildren(...stoppedPerms.map(p => {
      const b = Object.assign(document.createElement('button'), {
        type: 'button',
        className: 'mini-btn vide-quick-btn',
        title: p.dossier
      });
      b.append(
        creerIconeProjet(p.dossier, 'quick-proj-ico', 15),
        Object.assign(document.createElement('span'), { textContent: `▶ ${nomDossier(p.dossier)}` })
      );
      b.addEventListener('click', () => avecChargement(b, async () => {
        const r = await api('action', { nom: 'demarrer-permanente', id: p.id }).catch(e => ({ ok: false, message: e.message }));
        toast(r.message, !r.ok); await sonder();
      }));
      return b;
    }));
  }

  const runningPermCount = perms.filter(p => p.actif).length;
  const runningCount = entries.filter(e => e.actif).length;
  const stoppedCount = entries.length - runningCount;
  if (cpt) cpt.textContent = String(entries.length);
  if (actifsPill) {
    actifsPill.hidden = runningCount === 0;
    actifsPill.textContent = t('ui.proj.active_count', { active: runningCount });
  }
  if (btnMulti) btnMulti.hidden = insts.length < 2;
  const btnReconTs = $('#btn-reconnect-tailscale');
  if (btnReconTs) {
    const hasFunnel = configuredTunnel === 'funnel'
      || perms.some(p => String(p.tunnelMode || '').toLowerCase() === 'funnel')
      || (dernierMcp && String(dernierMcp.tunnel || '').toLowerCase() === 'funnel');
    btnReconTs.hidden = !hasFunnel || entries.length === 0;
  }
  if (btnAll) btnAll.hidden = !perms.some(p => !p.actif);
  if (btnStopAll) btnStopAll.hidden = runningPermCount < 2;
  if (filtreEtatEl) {
    const showStateFilter = runningCount > 0 && stoppedCount > 0;
    filtreEtatEl.hidden = !showStateFilter;
    if (!showStateFilter && projEtatFiltre !== 'tous') {
      projEtatFiltre = 'tous';
      for (const b of filtreEtatEl.querySelectorAll('[data-proj-filtre]')) {
        b.setAttribute('aria-pressed', String(b.dataset.projFiltre === 'tous'));
      }
    }
  }
  if (triEl) {
    triEl.hidden = entries.length < 2;
    if (triEl.value !== projTri) triEl.value = projTri;
  }
  if (filtreEl) {
    filtreEl.hidden = entries.length < 2;
    if (filtreEl.hidden && filtreEl.value) filtreEl.value = '';
  }

  const toolbarEl = $('#proj-toolbar');
  if (toolbarEl) {
    toolbarEl.hidden = entries.length === 0;
  }
  appliquerProjLayoutUI();
  const ajoutCard = $('#carte-ajout-projet');
  if (ajoutCard && !ajoutProjetTouched && entries.length === 0) {
    ouvrirAjoutProjet(true, false);
  }
  const q = (filtreEl && !filtreEl.hidden ? filtreEl.value : '').trim().toLowerCase();
  const visibles = entries.filter(e => {
    if (projRegles.hideStopped && !e.actif) return false;
    if (projEtatFiltre === 'actifs' && !e.actif) return false;
    if (projEtatFiltre === 'arretes' && e.actif) return false;
    if (q && !`${nomDossier(e.dossier)} ${e.slug} ${e.dossier}`.toLowerCase().includes(q)) return false;
    return true;
  });

  const orderedVisibles = projRegles.groupByState
    ? [...visibles.filter(e => e.actif), ...visibles.filter(e => !e.actif)]
    : visibles;
  const visibleKeys = orderedVisibles.map(e => e.key);
  const rulesSig = JSON.stringify(projRegles);
  const transSig = [...projTransitions.entries()].map(([k, v]) => `${k}=${v}`).join(',');
  const sig = orderedVisibles.map(e => `${e.key}:${e.slug}:${e.dossier}:${e.port}:${e.actif ? 1 : 0}:${e.isSandbox ? 1 : 0}:${e.isSelected ? 1 : 0}:${e.tunnelOk ? 1 : 0}:${e.tunnelRepairing ? 1 : 0}:${e.linkReady ? 1 : 0}:${e.autostart ? 1 : 0}:${e.lienApercu}:${e.overrideCount}:${(e.overrideBadges || []).join(',')}:${e.gitBranch}:${e.hasCustomIcon ? 1 : 0}:${e.estFav ? 1 : 0}:${e.calls}:${e.errors}:${e.lastActivityTs}`).join('|') + '|' + (sandboxCanStart ? 1 : 0) + '|' + q + '|' + projEtatFiltre + '|' + projTri + '|' + projVue + '|' + projCols + '|' + rulesSig + '|' + projOrdre.join(',') + '|' + langue + '|' + transSig;
  if (cont.dataset.sig === sig) return;
  if (cont.querySelector('.perm-more-pop:not([hidden])')) {
    permRenderDiffere = true;
    return;
  }
  permRenderDiffere = false;
  cont.dataset.sig = sig;
  const scrollSnap = getScrollPanneauActif();
  if (!orderedVisibles.length) {
    cont.replaceChildren(Object.assign(document.createElement('p'), { className: 'doux perm-vide', textContent: (q || projEtatFiltre !== 'tous' || projRegles.hideStopped) ? t('ui.settings.no_match') : t('ui.proj.empty') }));
    restaurerScrollPanneau(scrollSnap);
    return;
  }
  const setCardTransition = (key, phase) => {
    if (phase) projTransitions.set(key, phase);
    else projTransitions.delete(key);
    majGlobalProgress();
    if (dernierMcp) majCartePermanentes(dernierMcp.permanentes || [], dernierMcp.instances || [], dernierMcp.port || 0);
  };
  const buildCard = (p, visIdx) => {
    const tr = projTransitions.get(p.key) || '';
    const card = Object.assign(document.createElement('div'), {
      className: 'perm-card' + (p.actif ? ' actif' : '') + (p.isSelected ? ' selectionne' : '') + (p.hasCustomIcon ? ' has-custom-icon' : '') + (tr ? ' en-transition' : ''),
      draggable: orderedVisibles.length > 1
    });
    card.dataset.projKey = p.key;
    card.dataset.projIndex = String(visIdx);
    if (orderedVisibles.length > 1) {
      card.addEventListener('dragstart', ev => {
        if (ev.target && ev.target.closest && ev.target.closest('button, a, input, select')) {
          ev.preventDefault();
          return;
        }
        projDragKey = p.key;
        card.classList.add('is-dragging');
        if (ev.dataTransfer) {
          ev.dataTransfer.effectAllowed = 'move';
          try { ev.dataTransfer.setData('text/x-rebound-project', p.key); } catch {}
        }
      });
      card.addEventListener('dragover', ev => {
        if (!projDragKey || projDragKey === p.key) return;
        ev.preventDefault();
        if (ev.dataTransfer) ev.dataTransfer.dropEffect = 'move';
        const rect = card.getBoundingClientRect();
        const after = projVue === 'liste'
          ? (ev.clientY > rect.top + rect.height / 2)
          : (ev.clientX > rect.left + rect.width / 2);
        card.classList.toggle('drag-over-before', !after);
        card.classList.toggle('drag-over-after', after);
      });
      card.addEventListener('dragleave', () => {
        card.classList.remove('drag-over-before', 'drag-over-after');
      });
      card.addEventListener('drop', ev => {
        if (!projDragKey || projDragKey === p.key) return;
        ev.preventDefault();
        ev.stopPropagation();
        const rect = card.getBoundingClientRect();
        const after = projVue === 'liste'
          ? (ev.clientY > rect.top + rect.height / 2)
          : (ev.clientX > rect.left + rect.width / 2);
        const dragged = projDragKey;
        projDragKey = '';
        card.classList.remove('drag-over-before', 'drag-over-after');
        reordonnerProjets(dragged, p.key, after, visibleKeys);
      });
      card.addEventListener('dragend', () => {
        projDragKey = '';
        card.classList.remove('is-dragging');
        for (const c of cont.querySelectorAll('.perm-card.drag-over-before, .perm-card.drag-over-after')) {
          c.classList.remove('drag-over-before', 'drag-over-after');
        }
      });
    }
    const top = Object.assign(document.createElement('div'), { className: 'perm-card-top' });
    if (p.actif) {
      top.title = t('ui.proj.card_hint_click');
      top.addEventListener('click', ev => {
        if (ev.target.closest('button, a, input')) return;
        if (instancePort === p.port) return;
        choisirProjet(p.port); sonder(); sonderScene();
      });
      top.addEventListener('dblclick', ev => {
        if (ev.target.closest('button, a, input')) return;
        if (instancePort !== p.port) choisirProjet(p.port);
        ouvrirOnglet('studio'); sonder(); sonderScene();
      });
    }
    const left = Object.assign(document.createElement('div'), { className: 'perm-card-ident' });
    if (orderedVisibles.length > 1) {
      left.append(Object.assign(document.createElement('span'), {
        className: 'perm-drag-handle',
        textContent: '⋮⋮',
        title: t('ui.proj.drag_hint'),
        'aria-hidden': 'true'
      }));
    }
    const dot = Object.assign(document.createElement('span'), { className: 'perm-dot' + (tr ? ' busy' : (p.actif ? ' on' : '')) });
    const ico = creerIconeProjet(p.dossier, 'perm-card-ico', p.hasCustomIcon ? 30 : 20, p.hasCustomIcon);
    const nom = Object.assign(document.createElement('strong'), { className: 'perm-card-nom', textContent: nomDossier(p.dossier), title: p.dossier });
    const pinBtn = Object.assign(document.createElement('button'), {
      type: 'button',
      className: 'perm-pin-btn',
      textContent: p.estFav ? '★' : '☆',
      title: t(p.estFav ? 'ui.launch.unpin' : 'ui.launch.pin'),
      'aria-label': t(p.estFav ? 'ui.launch.unpin' : 'ui.launch.pin'),
      'aria-pressed': String(!!p.estFav)
    });
    pinBtn.addEventListener('click', ev => {
      ev.stopPropagation();
      basculerFavori(p.dossier);
      if (dernierMcp) majCartePermanentes(dernierMcp.permanentes || [], dernierMcp.instances || [], dernierMcp.port || 0);
    });
    left.append(dot, ico, nom, pinBtn);
    if (p.slug) {
      left.append(Object.assign(document.createElement('code'), { className: 'perm-slug-badge', textContent: `/${p.slug}` }));
    }
    if (p.gitBranch) {
      left.append(Object.assign(document.createElement('span'), { className: 'badge-git-branch', textContent: `⎇ ${p.gitBranch}`, title: `Git: ${p.gitBranch}` }));
    }

    const statusWrap = Object.assign(document.createElement('span'), { className: 'perm-card-status' });
    if (tr) {
      const trKey = tr === 'starting' ? 'ui.proj.state_starting' : tr === 'stopping' ? 'ui.proj.state_stopping' : tr === 'restarting' ? 'ui.proj.state_restarting' : tr === 'repairing' ? 'ui.proj.state_repairing' : 'ui.proj.state_sandbox';
      statusWrap.append(Object.assign(document.createElement('span'), { className: 'badge-transition', textContent: t(trKey) }));
    } else if (p.isSandbox) {
      statusWrap.append(Object.assign(document.createElement('span'), { className: 'instance-badge-actif', textContent: `🛡 ${t('ui.launch.mode_sandbox')}` }));
    } else if (!p.isPerm) {
      statusWrap.append(Object.assign(document.createElement('span'), { className: 'badge-mode', textContent: `${t('ui.proj.temp_badge')} · :${p.port}` }));
    } else {
      statusWrap.append(Object.assign(document.createElement('span'), {
        className: p.actif ? 'instance-badge-actif' : 'badge-mode',
        textContent: `${p.actif ? t('ui.perm.running') : t('ui.perm.stopped')} · :${p.port}`
      }));
    }
    top.append(left, statusWrap);

    const meta = Object.assign(document.createElement('div'), { className: 'perm-card-meta' });
    if (projRegles.showPath) {
      meta.append(Object.assign(document.createElement('div'), { className: 'instance-card-path', textContent: p.dossier, title: p.dossier }));
    }
    if (projRegles.showUrl && p.lienApercu) {
      const canCopyPreview = p.actif && p.linkReady;
      const linkCode = Object.assign(document.createElement('code'), {
        className: 'perm-link-preview' + (canCopyPreview ? ' cliquable' : ''),
        textContent: p.lienApercu,
        title: canCopyPreview
          ? t('ui.proj.click_copy')
          : (p.actif ? t('ui.link.unavailable_tunnel') : t('ui.link.unavailable_stopped'))
      });
      if (canCopyPreview) {
        linkCode.addEventListener('click', () => avecChargement(linkCode, async () => {
          const payload = (p.isPerm && !p.isSandbox) ? { nom: 'lien-permanente', id: p.id } : { nom: 'lien', port: p.port };
          const r = await api('action', payload).catch(e => ({ ok: false, message: e.message }));
          if (r.ok) animerCopie(linkCode);
          toast(r.message, !r.ok);
        }));
      }
      meta.append(linkCode);
    }

    const tags = Object.assign(document.createElement('div'), { className: 'perm-card-tags' });
    if (projRegles.showMetrics && (p.actif || p.calls > 0 || p.errors > 0)) {
      const mParts = [p.calls > 0 ? t('ui.proj.metrics_calls', { calls: p.calls }) : t('ui.proj.metrics_idle')];
      if (p.errors > 0) mParts.push(t('ui.proj.metrics_errors', { errs: p.errors }));
      tags.append(Object.assign(document.createElement('span'), {
        className: 'perm-metrics-badge' + (p.errors > 0 ? ' has-errors' : ''),
        textContent: mParts.join(' · ')
      }));
    }
    if (insts.length > 1 && p.isSelected) {
      tags.append(Object.assign(document.createElement('span'), { className: 'badge-mode badge-viewing', textContent: '● ' + t('ui.proj.viewing') }));
    }
    if (p.actif && !p.tunnelOk && p.tunnelRepairing) {
      tags.append(Object.assign(document.createElement('span'), { className: 'tunnel-repairing-badge', textContent: '↻ ' + t('ui.proj.state_repairing') }));
    } else if (p.actif && !p.tunnelOk) {
      tags.append(Object.assign(document.createElement('span'), { className: 'tunnel-down-badge', textContent: '⚠ ' + t('ui.perm.tunnel_down') }));
    }
    if (p.overrideCount > 0) {
      const ovBtn = Object.assign(document.createElement('button'), {
        type: 'button',
        className: 'badge-mode badge-proj-ov cliquable',
        textContent: t('ui.proj.badge_overrides', { count: p.overrideCount }),
        title: t('ui.proj.settings_title')
      });
      ovBtn.addEventListener('click', () => ouvrirReglagesProjet(p.dossier));
      tags.append(ovBtn);
      for (const b of (p.overrideBadges || [])) {
        const lbl = b === 'ro' ? '🔒 RO'
          : b === 'shell' ? '🐚 shell'
          : b === 'lan' ? '🌐 LAN'
          : b === 'no-jail' ? '🔓 no-jail'
          : b === 'trust:undoable' ? '↺ undoable'
          : b === 'trust:full' ? '⚡ full'
          : b === 'trust:standard' ? 'standard'
          : b === 'tasks' ? '⚙ tasks'
          : b === 'mcp' ? '🔌 mcp'
          : b === 'lsp' ? '🧠 lsp'
          : b === 'sandbox' ? '🛡 sandbox'
          : b === 'worktree' ? '🌿 worktree'
          : '';
        if (lbl) tags.append(Object.assign(document.createElement('span'), { className: 'badge-mode badge-proj-ov', textContent: lbl }));
      }
    }

    const foot = Object.assign(document.createElement('div'), { className: 'perm-card-foot' });
    const mainActs = Object.assign(document.createElement('div'), { className: 'perm-foot-main' });
    const utilActs = Object.assign(document.createElement('div'), { className: 'perm-foot-utils' });

    const estFav = favNormSet.has(normPath(p.dossier));
    if (estFav) {
      tags.append(Object.assign(document.createElement('span'), { className: 'badge-mode badge-fav-pin', textContent: '★', title: t('ui.launch.favorites') }));
    }
    if (p.isPerm && p.autostart) {
      tags.append(Object.assign(document.createElement('span'), { className: 'badge-mode badge-auto-tag', textContent: '↻ ' + t('ui.proj.auto_badge'), title: t('ui.perm.auto_title') }));
    }

    const menuItems = [];
    const addMenuBtn = (ico, label, cls, onClick) => {
      const btn = Object.assign(document.createElement('button'), { type: 'button', className: 'perm-more-item' + (cls ? ' ' + cls : ''), role: 'menuitem' });
      btn.append(
        Object.assign(document.createElement('span'), { className: 'perm-more-ico', textContent: ico }),
        Object.assign(document.createElement('span'), { textContent: label })
      );
      btn.addEventListener('click', ev => {
        ev.stopPropagation();
        fermerMenusCartes();
        onClick(btn);
      });
      menuItems.push(btn);
    };

    if (p.actif) {
      const bCopy = Object.assign(document.createElement('button'), {
        type: 'button',
        className: 'mini-btn principal',
        textContent: t('ui.btn.copy_link'),
        disabled: !p.linkReady,
        title: p.linkReady ? '' : t('ui.link.unavailable_tunnel')
      });
      bCopy.addEventListener('click', () => avecChargement(bCopy, async () => {
        const payload = (p.isPerm && !p.isSandbox) ? { nom: 'lien-permanente', id: p.id } : { nom: 'lien', port: p.port };
        const r = await api('action', payload).catch(e => ({ ok: false, message: e.message }));
        if (r.ok) animerCopie(bCopy);
        toast(r.message, !r.ok);
      }));

      const bStudio = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn btn-perm-studio', textContent: t('ui.launch.view_studio') });
      bStudio.addEventListener('click', () => {
        if (instancePort !== p.port) choisirProjet(p.port);
        ouvrirOnglet('studio'); sonder(); sonderScene();
      });

      mainActs.append(bCopy, bStudio);
      if (p.isPerm && !p.tunnelOk && !p.tunnelRepairing) {
        const bRepair = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn principal', textContent: t('ui.perm.repair_tunnel') });
        bRepair.addEventListener('click', () => avecChargement(bRepair, async () => {
          setCardTransition(p.key, 'repairing');
          try {
            const r = await api('action', { nom: 'reparer-tunnel', id: p.id }).catch(e => ({ ok: false, message: e.message }));
            toast(r.message, !r.ok); await sonder();
          } finally { setCardTransition(p.key, ''); }
        }));
        mainActs.append(bRepair);
      }

      const bStop = Object.assign(document.createElement('button'), {
        type: 'button',
        className: 'mini-btn danger',
        textContent: p.isSandbox ? t('ui.proj.stop_sandbox') : t('ui.perm.stop')
      });
      bStop.addEventListener('click', () => {
        const msg = p.isSandbox
          ? t('ui.confirm.stop_sandbox')
          : t('ui.confirm.stop_project', { name: p.slug ? `/${p.slug}` : nomDossier(p.dossier) });
        confirmerAction(msg, () => avecChargement(bStop, async () => {
          setCardTransition(p.key, 'stopping');
          try {
            const payload = p.isSandbox
              ? { nom: 'eteindre' }
              : (p.isPerm ? { nom: 'arreter-permanente', id: p.id } : { nom: 'arreter-instance', port: p.port });
            const r = await api('action', payload).catch(e => ({ ok: false, message: e.message }));
            toast(r.message, !r.ok); await sonder();
          } finally { setCardTransition(p.key, ''); }
        }));
      });
      utilActs.append(bStop);

      addMenuBtn('⚡', t('ui.studio.session_drawer_heading'), 'btn-perm-session', () => {
        if (instancePort !== p.port) choisirProjet(p.port);
        ouvrirOnglet('seance'); sonder(); sonderScene();
      });
      if (p.isPerm && !p.isSandbox) {
        addMenuBtn('↻', t('ui.perm.restart_title'), '', () => {
          confirmerAction(t('ui.confirm.restart_project', { name: p.slug ? `/${p.slug}` : nomDossier(p.dossier) }), () => {
            setCardTransition(p.key, 'restarting');
            api('action', { nom: 'redemarrer-permanente', id: p.id })
              .catch(e => ({ ok: false, message: e.message }))
              .then(async r => { toast(r.message, !r.ok); await sonder(); })
              .finally(() => setCardTransition(p.key, ''));
          });
        });
      }
      if (!p.isPerm) {
        addMenuBtn('📌', t('ui.proj.save_perm'), '', async () => {
          const r = await api('action', { nom: 'ajouter-permanente', dossier: p.dossier, slug: '', demarrer: false, autostart: true }).catch(e => ({ ok: false, message: e.message }));
          toast(r.message, !r.ok); await sonder();
        });
      }
    } else {
      const bStart = Object.assign(document.createElement('button'), {
        type: 'button',
        className: 'mini-btn principal',
        textContent: t('ui.perm.start')
      });
      bStart.addEventListener('click', () => avecChargement(bStart, async () => {
        setCardTransition(p.key, 'starting');
        try {
          const r = await api('action', { nom: 'demarrer-permanente', id: p.id }).catch(e => ({ ok: false, message: e.message }));
          toast(r.message, !r.ok); await sonder();
        } finally { setCardTransition(p.key, ''); }
      }));

      const bSandbox = Object.assign(document.createElement('button'), {
        type: 'button',
        className: 'mini-btn',
        textContent: t('ui.proj.start_sandbox_btn'),
        title: t('ui.proj.start_sandbox_title'),
        disabled: !sandboxCanStart
      });
      bSandbox.addEventListener('click', () => lancerBacAvecSecurite(p.dossier, bSandbox, p.id, p.key, setCardTransition));

      mainActs.append(bStart, bSandbox);
    }

    addMenuBtn('⚙', t('ui.proj.settings_title'), '', () => ouvrirReglagesProjet(p.dossier));
    addMenuBtn('📂', t('ui.launch.open_folder'), '', async () => {
      const r = await api('action', { nom: 'ouvrir-dossier', dossier: p.dossier }).catch(e => ({ ok: false, message: e.message }));
      toast(r.message, !r.ok);
    });
    if (p.isPerm) {
      addMenuBtn('✎', t('ui.perm.rename_title'), '', () => ouvrirRenommer(p));
      const lblAuto = Object.assign(document.createElement('label'), { className: 'perm-more-item perm-more-check', title: t('ui.perm.auto_title') });
      const cbAuto = Object.assign(document.createElement('input'), { type: 'checkbox', checked: p.autostart });
      cbAuto.addEventListener('change', async () => {
        const r = await api('action', { nom: 'basculer-autostart', id: p.id, autostart: cbAuto.checked }).catch(e => ({ ok: false, message: e.message }));
        toast(r.message, !r.ok); await sonder();
      });
      lblAuto.append(cbAuto, Object.assign(document.createElement('span'), { textContent: t('ui.perm.auto_title') }));
      menuItems.push(lblAuto);
    }
    addMenuBtn(estFav ? '★' : '☆', t(estFav ? 'ui.launch.unpin' : 'ui.launch.pin'), estFav ? 'est-fav' : '', () => {
      basculerFavori(p.dossier);
      if (dernierMcp) majCartePermanentes(dernierMcp.permanentes || [], dernierMcp.instances || [], dernierMcp.port || 0);
    });
    if (p.isPerm) {
      menuItems.push(Object.assign(document.createElement('div'), { className: 'perm-more-sep', role: 'separator' }));
      addMenuBtn('✕', t('ui.perm.remove'), 'danger', () => {
        window.ouvrirSupprimerProjet?.(p);
      });
    }

    if (orderedVisibles.length > 1) {
      const reorderWrap = Object.assign(document.createElement('div'), { className: 'perm-reorder-btns' });
      const bUp = Object.assign(document.createElement('button'), {
        type: 'button',
        className: 'mini-btn perm-reorder-btn',
        textContent: '↑',
        title: t('ui.proj.move_up'),
        'aria-label': t('ui.proj.move_up'),
        disabled: visIdx === 0
      });
      bUp.dataset.projMove = 'up';
      bUp.addEventListener('click', ev => {
        ev.stopPropagation();
        deplacerProjetDirection(p.key, -1, visibleKeys);
      });
      const bDown = Object.assign(document.createElement('button'), {
        type: 'button',
        className: 'mini-btn perm-reorder-btn',
        textContent: '↓',
        title: t('ui.proj.move_down'),
        'aria-label': t('ui.proj.move_down'),
        disabled: visIdx === orderedVisibles.length - 1
      });
      bDown.dataset.projMove = 'down';
      bDown.addEventListener('click', ev => {
        ev.stopPropagation();
        deplacerProjetDirection(p.key, 1, visibleKeys);
      });
      reorderWrap.append(bUp, bDown);
      utilActs.append(reorderWrap);
    }

    const moreWrap = Object.assign(document.createElement('div'), { className: 'perm-more-wrap' });
    const bMore = Object.assign(document.createElement('button'), {
      type: 'button',
      className: 'mini-btn mini-ico perm-more-btn',
      textContent: '⋯',
      title: t('ui.proj.more_actions'),
      'aria-label': t('ui.proj.more_actions'),
      'aria-expanded': 'false',
      'aria-haspopup': 'menu'
    });
    const morePop = Object.assign(document.createElement('div'), { className: 'perm-more-pop', hidden: true, role: 'menu' });
    morePop.append(...menuItems);
    bMore.addEventListener('click', ev => {
      ev.stopPropagation();
      const willOpen = morePop.hidden;
      fermerTousMenus('perm-more');
      fermerMenusCartes(morePop);
      morePop.hidden = !willOpen;
      bMore.setAttribute('aria-expanded', String(willOpen));
      card.classList.toggle('menu-ouvert', willOpen);
      if (willOpen) positionnerPopover(morePop);
    });
    moreWrap.append(bMore, morePop);
    utilActs.append(moreWrap);

    foot.append(mainActs, utilActs);
    const parts = [top];
    if (meta.childElementCount > 0) parts.push(meta);
    if (tags.childElementCount > 0) parts.push(tags);
    parts.push(foot);
    card.append(...parts);
    return card;
  };

  const renderedNodes = [];
  if (projRegles.groupByState) {
    const activeItems = orderedVisibles.filter(e => e.actif);
    const stoppedItems = orderedVisibles.filter(e => !e.actif);
    let idxCounter = 0;
    const addGroup = (labelKey, groupKey, items) => {
      if (!items.length) return;
      const hdr = Object.assign(document.createElement('div'), { className: 'perm-group-header' });
      hdr.dataset.projGroup = groupKey;
      hdr.append(
        Object.assign(document.createElement('span'), { textContent: t(labelKey) }),
        Object.assign(document.createElement('span'), { className: 'perm-group-count', textContent: String(items.length) })
      );
      renderedNodes.push(hdr);
      for (const item of items) {
        renderedNodes.push(buildCard(item, idxCounter++));
      }
    };
    addGroup('ui.proj.group_active', 'actifs', activeItems);
    addGroup('ui.proj.group_stopped', 'arretes', stoppedItems);
  } else {
    orderedVisibles.forEach((item, idx) => renderedNodes.push(buildCard(item, idx)));
  }
  cont.replaceChildren(...renderedNodes);
  restaurerScrollPanneau(scrollSnap);
}
// Rebuilding a list keeps the keyboard focus on the same session (data-sid) and the same button.
function remplacerEnGardantFocus(cont, noeuds) {
  const actif = cont.contains(document.activeElement) ? document.activeElement : null;
  const sid = actif?.closest('[data-sid]')?.dataset.sid;
  const parmi = racineListe => [racineListe, ...racineListe.querySelectorAll('button, [tabindex]')];
  const zone = () => (sid ? cont.querySelector(`[data-sid="${CSS.escape(sid)}"]`) : cont);
  const rang = actif ? parmi(zone()).indexOf(actif) : -1;
  cont.replaceChildren(...noeuds);
  if (rang >= 0 && zone()) parmi(zone())[rang]?.focus({ preventScroll: true });
}
function majBandeauSessionsStudio(sessList, enCours = []) {
  const strip = $('#studio-sessions-strip');
  if (!strip) return;
  const list = Array.isArray(sessList) ? sessList : [];
  // A lone agent is named too, as soon as there is something to say about it.
  strip.hidden = !list.some(s => list.length > 1 || infoSession(s.id).hasExplicitTitle || ouEstAgent(s.id));
  if (strip.hidden) {
    if (strip.dataset.sig) {
      strip.dataset.sig = '';
      strip.replaceChildren();
    }
    return;
  }
  const liveBySess = new Map();
  for (const a of (enCours || [])) {
    if (a && a.sessionId && !liveBySess.has(a.sessionId)) {
      liveBySess.set(a.sessionId, { outil: a.outil || '', cible: a.cible || '' });
    }
  }
  const sig = list.map(s => {
    const meta = infoSession(s.id);
    const live = liveBySess.get(s.id);
    return `${s.id}:${meta.label}:${meta.hasExplicitTitle ? 1 : 0}:${s.active || 0}:${(live && live.outil) || s.activeTool || ''}:${(live && live.cible) || s.activeTarget || ''}:${s.lastTool || ''}:${s.lastTarget || ''}:${s.calls || 0}:${ouEstAgent(s.id)}`;   // the idle time is refreshed in place (data-idle-since)
  }).join('|') + '|' + sessionFiltre + '|' + langue;
  if (strip.dataset.sig === sig) return;
  strip.dataset.sig = sig;

  const nodes = [];
  if (sessionFiltre) {
    const bAll = Object.assign(document.createElement('button'), {
      type: 'button',
      className: 'sess-strip-all',
      textContent: t('ui.studio.all_sessions', { count: list.length }),
      title: t('ui.session.unfilter')
    });
    bAll.addEventListener('click', () => {
      sessionFiltre = '';
      resetVueStudio();
      sonder();
      sonderScene();
    });
    nodes.push(bAll);
  }

  for (const s of list) {
    const meta = infoSession(s.id);
    const live = liveBySess.get(s.id);
    const isActif = Boolean(s.active > 0 || live);
    const curTool = (live && live.outil) || s.activeTool || s.lastTool || '';
    const curTarget = (live && live.cible) || s.activeTarget || s.lastTarget || '';
    const ico = ICONES[curTool] || (isActif ? '⚡' : '🤖');
    const card = document.createElement('div');
    card.className = 'sess-card' + (isActif ? ' actif' : '') + (sessionFiltre === s.id ? ' filtre' : '');
    card.style.setProperty('--sess-c', meta.couleur);
    card.setAttribute('role', 'button');
    card.tabIndex = 0;
    card.setAttribute('aria-pressed', String(sessionFiltre === s.id));
    const recentTxt = Array.isArray(s.recentTargets) && s.recentTargets.length
      ? `\n${s.recentTargets.join(', ')}`
      : '';
    card.title = `${meta.label} (${s.client || 'MCP'} · ${t('ui.studio.calls_count', { count: s.calls || 0 })})${ouEstAgent(s.id) ? '\n' + ouEstAgent(s.id) : ''}${recentTxt}\n${t('ui.studio.session_filter_hint')}`;

    const head = document.createElement('div');
    head.className = 'sess-card-head';
    const dot = Object.assign(document.createElement('span'), { className: 'sess-dot' });
    const name = Object.assign(document.createElement('span'), { className: 'sess-card-name', textContent: meta.baseLabel });
    head.append(dot, name);
    if (meta.focus) {
      const topic = Object.assign(document.createElement('span'), {
        className: 'sess-card-topic' + (meta.hasExplicitTitle ? '' : ' inferred'),
        textContent: meta.focus
      });
      head.append(topic);
    }
    const ou = ouEstAgent(s.id);
    if (ou) head.append(Object.assign(document.createElement('span'), { className: 'sess-card-ou', textContent: ongletsAgents.get(s.id).profil || ongletsAgents.get(s.id).compte, title: ou }));
    const renBtn = Object.assign(document.createElement('button'), {
      type: 'button',
      className: 'sess-card-rename',
      textContent: '✎',
      title: t('ui.studio.session_rename_btn'),
      'aria-label': t('ui.studio.session_rename_btn')
    });
    renBtn.addEventListener('click', ev => {
      ev.stopPropagation();
      ouvrirRenommageSession(s.id);
    });
    head.append(renBtn);

    const act = document.createElement('div');
    act.className = 'sess-card-act';
    const actMain = curTool
      ? `${ico} ${curTool}${curTarget ? ' · ' + curTarget : ''}`
      : `${ico} ${t('ui.studio.calls_count', { count: s.calls || 0 })}`;
    const actSpan = Object.assign(document.createElement('span'), { className: 'sess-card-act-txt', textContent: actMain });
    act.append(actSpan);
    if (!isActif && (s.idleSec != null || s.lastActionAt)) {
      const nowMs = Date.now();
      const idleSec = calculerIdleSecSession(s, nowMs);
      const idleSinceMs = s.lastActionAt && Number.isFinite(Date.parse(s.lastActionAt))
        ? Date.parse(s.lastActionAt)
        : (nowMs - idleSec * 1000);
      const idleSpan = Object.assign(document.createElement('span'), {
        className: 'sess-card-idle' + (agentIdleAlertMin > 0 && idleSec >= agentIdleAlertMin * 60 ? ' warn' : ''),
        textContent: formaterIdleSession(idleSec)
      });
      idleSpan.dataset.idleSince = String(idleSinceMs);
      act.append(idleSpan);
    }

    const toggleFilter = () => {
      sessionFiltre = sessionFiltre === s.id ? '' : s.id;
      resetVueStudio();
      sonder();
      sonderScene();
    };
    card.addEventListener('click', toggleFilter);
    card.addEventListener('keydown', ev => {
      if (ev.target === card && (ev.key === 'Enter' || ev.key === ' ')) {
        ev.preventDefault();
        toggleFilter();
      }
    });
    card.addEventListener('dblclick', ev => {
      ev.stopPropagation();
      ouvrirRenommageSession(s.id);
    });
    card.append(head, act);
    card.dataset.sid = s.id;
    nodes.push(card);
  }
  remplacerEnGardantFocus(strip, nodes);
  marquerAgents();
}
if ($('#barre-agents-pill')) {
  $('#barre-agents-pill').addEventListener('click', () => {
    if (ongletActuel !== 'studio') {
      ouvrirOnglet('studio');
    } else {
      const btn = $('#sessions-pilules .sessions-menu-btn');
      if (btn && !$('#sessions-pilules')?.hidden) btn.click();
    }
  });
}
function majSessionsSeance(sessList) {
  const cont = $('#mcp-sessions');
  if (!cont) return;
  const sig = sessList.map(s => `${s.id}:${infoSession(s.id)?.label || s.label}:${s.client || ''}:${s.calls}:${s.errors}:${s.active || 0}:${s.lastTool || ''}:${s.lastTarget || ''}:${Math.floor(calculerIdleSecSession(s) / 15)}:${sessionFiltre === s.id ? 1 : 0}`).join('|') + '|' + langue + (vueMultiActive ? '|multi' : '');
  if (cont.dataset.sig === sig) return;
  cont.dataset.sig = sig;
  if (!sessList.length) { cont.replaceChildren(Object.assign(document.createElement('p'), { className: 'doux', textContent: t('ui.session.none_yet') })); return; }
  remplacerEnGardantFocus(cont, sessList.map(s => {
    const meta = infoSession(s.id);
    const row = Object.assign(document.createElement('div'), { className: 'session-row' + (s.active > 0 ? ' actif' : '') });
    row.dataset.sid = s.id;
    const info = Object.assign(document.createElement('div'), { className: 'session-row-info' });
    const tag = Object.assign(document.createElement('span'), { className: 'sess-tag', textContent: badgeSessionCourt(meta), title: meta.label });
    tag.style.setProperty('--sess-c', meta.couleur);
    const curTool = s.activeTool || s.lastTool || '';
    const curTarget = s.activeTarget || s.lastTarget || '';
    const detailParts = [
      s.client || 'MCP',
      `${t('ui.studio.calls_count', { count: s.calls || 0 })}${s.errors ? ` (${s.errors} err)` : ''}`
    ];
    if (curTool) detailParts.push(`${curTool}${curTarget ? ' · ' + curTarget : ''}`);
    if (!s.active && (s.idleSec != null || s.lastActionAt)) {
      detailParts.push(formaterIdleSession(calculerIdleSecSession(s)));
    }
    const txt = Object.assign(document.createElement('span'), { className: 'session-row-detail', textContent: detailParts.join(' · ') });
    info.append(tag, txt);
    const acts = Object.assign(document.createElement('div'), { className: 'session-row-actions' });
    const renBtn = Object.assign(document.createElement('button'), {
      type: 'button',
      className: 'mini-btn mini-ico',
      textContent: '✎',
      title: t('ui.studio.session_rename_btn')
    });
    renBtn.addEventListener('click', () => ouvrirRenommageSession(s.id));
    const enMulti = vueMultiActive;
    const btn = Object.assign(document.createElement('button'), {
      type: 'button', className: 'mini-btn session-row-filter',
      textContent: enMulti ? t('ui.session.filter_in_solo') : (sessionFiltre === s.id ? t('ui.session.unfilter') : t('ui.session.filter_btn'))
    });
    if (enMulti) btn.title = t('ui.session.filter_in_solo_title');
    btn.setAttribute('aria-pressed', String(!enMulti && sessionFiltre === s.id));
    btn.addEventListener('click', () => {
      // Vague 3B: in Multi the filter applies to the Solo view, so open the selected project in Solo filtered on this session
      if (vueMultiActive) { ouvrirSeanceTiroir(false); focusProjetDepuisMulti(portCibleSeance(), s.id); return; }
      sessionFiltre = sessionFiltre === s.id ? '' : s.id;
      resetVueStudio(); sonder(); sonderScene();
    });
    acts.append(renBtn, btn);
    row.append(info, acts);
    return row;
  }));
}
function majConfortBadges(m) {
  const cont = $('#confort-badges');
  if (!cont) return;
  const tm = (m && m.trustMode) || 'standard';
  const aa = (m && m.autoApproveRequests) || 'off';
  const sig = (m ? `${m.lectureSeule ? 1 : 0}:${m.shell ? 1 : 0}:${tm}:${aa}` : 'off') + '|' + langue;
  if (cont.dataset.sig === sig) return;
  cont.dataset.sig = sig;
  const pills = [
    { txt: t('ui.session.badge_batch_read'), ok: true },
    { txt: t('ui.session.badge_batch_write'), ok: true },
  ];
  if (m) {
    const tmKey = tm === 'full' ? 'ui.settings.trust_badge_full' : (tm === 'undoable' ? 'ui.settings.trust_badge_undoable' : 'ui.settings.trust_badge_standard');
    pills.push({ txt: '🛡 ' + t(tmKey), ok: tm !== 'standard' });
    if (aa !== 'off') {
      pills.push({ txt: '🤖 ' + t(aa === 'session' ? 'ui.settings.auto_approve_badge_session' : 'ui.settings.auto_approve_badge_safe'), ok: true });
    }
    pills.push({ txt: (m.lectureSeule ? '🔒 ' : '✏️ ') + t('ui.session.read_only') + ': ' + (m.lectureSeule ? 'ON' : 'OFF'), ok: !m.lectureSeule });
    pills.push({ txt: '⌨️ ' + t('ui.session.shell') + ': ' + (m.shell ? 'ON' : 'OFF'), ok: m.shell });
  }
  cont.replaceChildren(...pills.map(p => Object.assign(document.createElement('span'), { className: 'confort-pill' + (p.ok ? ' ok' : ''), textContent: p.txt })));
}
// Studio in-editor search (Ctrl+F)
let edMatches = [], edMatchIdx = -1;
function nettoyerRechercheEditeur() {
  for (const m of $('#ed-code').querySelectorAll('mark.ed-match')) m.replaceWith(document.createTextNode(m.textContent));
  $('#ed-code').normalize();
  edMatches = []; edMatchIdx = -1;
}
function lancerRechercheEditeur() {
  nettoyerRechercheEditeur();
  const q = ($('#ed-recherche-input').value || '').trim();
  const cpt = $('#ed-recherche-compte');
  if (!q) { cpt.textContent = '0/0'; return; }
  const re = new RegExp(q.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'), 'gi');
  const walker = document.createTreeWalker($('#ed-code'), NodeFilter.SHOW_TEXT);
  const nodes = [];
  while (walker.nextNode()) nodes.push(walker.currentNode);
  const ED_MATCH_MAX = 500;
  for (const n of nodes) {
    if (edMatches.length >= ED_MATCH_MAX) break;
    const val = n.nodeValue;
    if (!re.test(val)) continue;
    re.lastIndex = 0;
    const frag = document.createDocumentFragment();
    let last = 0, m;
    while ((m = re.exec(val)) !== null) {
      if (edMatches.length >= ED_MATCH_MAX) break;
      if (m.index > last) frag.append(document.createTextNode(val.slice(last, m.index)));
      const mk = Object.assign(document.createElement('mark'), { className: 'ed-match', textContent: m[0] });
      edMatches.push(mk);
      frag.append(mk);
      last = m.index + m[0].length;
    }
    if (last < val.length) frag.append(document.createTextNode(val.slice(last)));
    n.replaceWith(frag);
  }
  if (edMatches.length) allerMatchEditeur(0);
  else cpt.textContent = '0/0';
}
function allerMatchEditeur(idx) {
  if (!edMatches.length) return;
  if (edMatches[edMatchIdx]) edMatches[edMatchIdx].classList.remove('courant');
  edMatchIdx = (idx + edMatches.length) % edMatches.length;
  const cur = edMatches[edMatchIdx];
  cur.classList.add('courant');
  scrollDansConteneur(cur, $('#editeur'), 'center', false);
  $('#ed-recherche-compte').textContent = `${edMatchIdx + 1}/${edMatches.length}`;
}
function ouvrirRechercheEditeur() {
  $('#ed-recherche').hidden = false;
  $('#ed-recherche-input').focus();
  $('#ed-recherche-input').select();
  lancerRechercheEditeur();
}
function fermerRechercheEditeur() {
  $('#ed-recherche').hidden = true;
  nettoyerRechercheEditeur();
}
for (const c of document.querySelectorAll('input[data-mcp]')) c.addEventListener('change', async () => {
  const execChange = () => avecChargement(c, async () => {
    const targetPort = portCibleSeance();
    const r = await api('mcp-reglage', { port: targetPort, [c.dataset.mcp]: c.dataset.inverse ? !c.checked : c.checked }).catch(e => ({ ok: false, message: e.message }));
    toast(r.message, !r.ok);
    await rafraichirCibleSeance(targetPort);
  });
  if (c.dataset.mcp === 'skipJail' && c.checked) {
    c.checked = false;
    confirmerAction(t('ui.session.skip_jail_confirm'), async () => { c.checked = true; await execChange(); }, { always: true });
    return;
  }
  await execChange();
});
for (const s of document.querySelectorAll('select[data-mcp-select]')) s.addEventListener('change', async () => {
  await avecChargement(s, async () => {
    const targetPort = portCibleSeance();
    const rawVal = s.dataset.mcpSelect === 'budgetAppelMs' ? Number(s.value) : s.value;
    const r = await api('mcp-reglage', { port: targetPort, [s.dataset.mcpSelect]: rawVal }).catch(e => ({ ok: false, message: e.message }));
    toast(r.message, !r.ok);
    dernierSigAcces = '';
    await rafraichirCibleSeance(targetPort);
    if (!vueMultiActive) sonderScene();
  });
});
for (const b of document.querySelectorAll('#mcp-auto-approve-seg [data-aa-mode]')) b.addEventListener('click', async () => {
  const mode = b.dataset.aaMode || 'off';
  const applyMode = () => avecChargement(b, async () => {
    const targetPort = portCibleSeance();
    const r = await api('mcp-reglage', { port: targetPort, autoApproveRequests: mode }).catch(e => ({ ok: false, message: e.message }));
    toast(r.message, !r.ok);
    dernierSigAcces = '';
    await rafraichirCibleSeance(targetPort);
    if (!vueMultiActive) sonderScene();
  });
  if (mode === 'session' && b.getAttribute('aria-pressed') !== 'true') {
    confirmerAction(t('ui.confirm.auto_approve_session'), applyMode);
    return;
  }
  await applyMode();
});

// ---- Pinned favorite folder chips ----
function sauverFavoris() {
  localStorage.setItem('dossiers_favoris', JSON.stringify(favorisDossiers));
  garderPreference('favoris', { favoris: favorisDossiers });
}
function basculerFavori(chemin) {
  const norm = chemin.trim().toLowerCase();
  const idx = favorisDossiers.findIndex(f => f.trim().toLowerCase() === norm);
  if (idx >= 0) favorisDossiers.splice(idx, 1);
  else favorisDossiers.unshift(chemin);
  sauverFavoris();   // the whole list: "add" alone would put a new pin last on the server
  majPucesFavoris();
}
function creerPuceDossier(chemin, courant) {
  const norm = chemin.trim().toLowerCase();
  const epingle = favorisDossiers.some(f => f.trim().toLowerCase() === norm);
  const wrap = Object.assign(document.createElement('div'), { className: 'puce-dossier-wrap' + (norm === courant ? ' actif' : ''), title: chemin });
  const b = Object.assign(document.createElement('button'), { type: 'button', className: 'puce-dossier', title: chemin });
  b.append(
    creerIconeProjet(chemin, 'puce-dossier-ico', 14),
    Object.assign(document.createElement('span'), { textContent: nomDossier(chemin) })
  );
  b.addEventListener('click', () => {
    const inp = $('#perm-dos');
    if (inp) {
      inp.value = chemin;
      inp.dispatchEvent(new Event('change'));
      inp.focus();
    }
  });
  const star = Object.assign(document.createElement('button'), { type: 'button', className: 'puce-etoile' + (epingle ? ' epingle' : ''), textContent: epingle ? '★' : '☆', title: t(epingle ? 'ui.launch.unpin' : 'ui.launch.pin') });
  star.addEventListener('click', ev => { ev.stopPropagation(); basculerFavori(chemin); });
  wrap.append(b, star);
  return wrap;
}
function majPucesFavoris() {
  const norm = s => String(s || '').trim().replace(/[\\/]+$/, '').toLowerCase();
  const courant = norm($('#perm-dos')?.value || '');
  const wrapFav = $('#bloc-favoris'), contFav = $('#favoris-chips');
  if (wrapFav && contFav) {
    wrapFav.hidden = !favorisDossiers.length;
    contFav.replaceChildren(...favorisDossiers.slice(0, 8).map(c => creerPuceDossier(c, courant)));
  }
}

// ---- Browse dialog ----
async function choisirChemin(type, depart) {
  const { id } = await api('parcourir', { type, depart });
  for (;;) { await new Promise(r => setTimeout(r, 400)); const r = await api('parcourir-resultat', { id }); if (r.fini) return r.chemin; }
}
async function parcourirVers(bouton, champEl, type) {
  bouton.disabled = true; bouton.textContent = t('ui.launch.browsing');
  try { const c = await choisirChemin(type, champEl.value); if (c) { champEl.value = c; champEl.dispatchEvent(new Event('change')); } } catch (e) { toast(e.message, true); }
  bouton.disabled = false; bouton.textContent = t('ui.launch.browse');
}

// ---- Actions ----
document.addEventListener('click', async ev => {
  const b = ev.target.closest('[data-action]'); if (!b || b.disabled || b.classList.contains('en-cours')) return;
  const execAction = () => avecChargement(b, async () => {
    try {
      const r = await api('action', { nom: b.dataset.action, dossier: $('#perm-dos')?.value || '', port: instancePort });
      if (r.ok && b.dataset.action === 'lien') animerCopie(b);
      toast(r.message, !r.ok);
      await sonder();
      if (r.recharger) await chargerConfig();
    } catch (e) { toast(e.message, true); }
  });
  if (b.dataset.action === 'restaurer') {
    confirmerAction(t('ui.settings.restore_confirm'), execAction);
    return;
  }
  if (b.dataset.action === 'arreter-toutes-permanentes') {
    confirmerAction(t('ui.perm.stop_all_confirm'), execAction);
    return;
  }
  if (b.dataset.action === 'eteindre') {
    confirmerAction(t('ui.confirm.stop_sandbox'), execAction);
    return;
  }
  if (b.dataset.action === 'cle') {
    confirmerAction(t('ui.confirm.rotate_key'), execAction);
    return;
  }
  if ((b.dataset.action === 'allumer' || b.dataset.action === 'simple') && !($('#perm-dos')?.value || '').trim()) {
    ouvrirAjoutProjet(true, true);
    toast(t('srv.err.folder_missing'), true);
    return;
  }
  if (b.dataset.action === 'allumer') {
    await lancerBacAvecSecurite(($('#perm-dos')?.value || '').trim(), b, '', '', null);
    return;
  }
  await execAction();
});
if ($('#parcourir-perm')) {
  $('#parcourir-perm').addEventListener('click', ev => parcourirVers(ev.currentTarget, $('#perm-dos'), 'dossier'));
}
if ($('#perm-dos')) {
  const majSlugAuto = () => {
    const slugEl = $('#perm-slug');
    if (slugEl && (!slugEl.value.trim() || slugEl.dataset.auto === '1')) {
      slugEl.value = slugifierDossier($('#perm-dos').value);
      slugEl.dataset.auto = '1';
    }
  };
  $('#perm-dos').addEventListener('change', majSlugAuto);
  $('#perm-dos').addEventListener('input', majSlugAuto);
  $('#perm-dos').addEventListener('keydown', e => { if (e.key === 'Enter') { e.preventDefault(); ($('#btn-ajouter-demarrer-perm') || $('#btn-ajouter-perm'))?.click(); } });
  if ($('#perm-slug')) {
    $('#perm-slug').addEventListener('input', () => { $('#perm-slug').dataset.auto = '0'; });
    $('#perm-slug').addEventListener('keydown', e => { if (e.key === 'Enter') { e.preventDefault(); ($('#btn-ajouter-demarrer-perm') || $('#btn-ajouter-perm'))?.click(); } });
  }
}
$('#filtre-projets')?.addEventListener('input', () => {
  if (dernierMcp) majCartePermanentes(dernierMcp.permanentes || [], dernierMcp.instances || [], dernierMcp.port || 0);
});
$('#tri-projets')?.addEventListener('change', ev => {
  const next = ev.currentTarget.value;
  projTri = PROJ_TRIS.includes(next) ? next : 'actif';
  localStorage.setItem('proj_tri', projTri);
  sauverPrefs({ projectsSort: projTri });
  if (dernierMcp) majCartePermanentes(dernierMcp.permanentes || [], dernierMcp.instances || [], dernierMcp.port || 0);
});
$('#filtre-projets-etat')?.addEventListener('click', ev => {
  const b = ev.target.closest('[data-proj-filtre]');
  if (!b) return;
  projEtatFiltre = b.dataset.projFiltre || 'tous';
  for (const btn of $('#filtre-projets-etat').querySelectorAll('[data-proj-filtre]')) {
    btn.setAttribute('aria-pressed', String(btn === b));
  }
  if (dernierMcp) majCartePermanentes(dernierMcp.permanentes || [], dernierMcp.instances || [], dernierMcp.port || 0);
});
$('#vue-projets')?.addEventListener('click', ev => {
  const b = ev.target.closest('[data-proj-vue]');
  if (!b) return;
  const next = b.dataset.projVue;
  projVue = PROJ_VUES.includes(next) ? next : 'confort';
  localStorage.setItem('proj_vue', projVue);
  appliquerProjLayoutUI();
  if (dernierMcp) majCartePermanentes(dernierMcp.permanentes || [], dernierMcp.instances || [], dernierMcp.port || 0);
});
$('#cols-projets')?.addEventListener('change', ev => {
  const next = ev.currentTarget.value;
  projCols = PROJ_COLS.includes(next) ? next : 'auto';
  localStorage.setItem('proj_cols', projCols);
  appliquerProjLayoutUI();
  if (dernierMcp) majCartePermanentes(dernierMcp.permanentes || [], dernierMcp.instances || [], dernierMcp.port || 0);
});
$('#btn-proj-regles')?.addEventListener('click', ev => {
  ev.stopPropagation();
  const pop = $('#proj-regles-pop');
  if (!pop) return;
  const willOpen = pop.hidden;
  fermerTousMenus('proj-regles');
  pop.hidden = !willOpen;
  $('#btn-proj-regles')?.setAttribute('aria-expanded', String(willOpen));
  if (willOpen) positionnerPopover(pop, $('#btn-proj-regles'));
});
$('#proj-regles-pop')?.addEventListener('change', ev => {
  const cb = ev.target && ev.target.closest ? ev.target.closest('[data-proj-rule]') : null;
  if (!cb) return;
  const key = cb.dataset.projRule;
  if (!(key in PROJ_REGLES_DEF)) return;
  projRegles[key] = !!cb.checked;
  sauverProjRegles();
  appliquerProjLayoutUI();
  if (dernierMcp) majCartePermanentes(dernierMcp.permanentes || [], dernierMcp.instances || [], dernierMcp.port || 0);
});
$('#btn-proj-rules-reset')?.addEventListener('click', () => {
  confirmerAction(t('ui.confirm.reset_proj_rules'), () => {
    projRegles = { ...PROJ_REGLES_DEF };
    sauverProjRegles();
    appliquerProjLayoutUI();
    if (dernierMcp) majCartePermanentes(dernierMcp.permanentes || [], dernierMcp.instances || [], dernierMcp.port || 0);
  });
});
$('#btn-proj-order-reset')?.addEventListener('click', () => {
  confirmerAction(t('ui.confirm.reset_proj_order'), () => {
    projOrdre = [];
    sauverProjOrdre();
    appliquerProjLayoutUI();
    if (dernierMcp) majCartePermanentes(dernierMcp.permanentes || [], dernierMcp.instances || [], dernierMcp.port || 0);
  });
});
$('#btn-proj-multi')?.addEventListener('click', () => {
  ouvrirOnglet('studio');
  basculerVueMulti(true);
});
$('#btn-toggle-ajout-projet')?.addEventListener('click', () => {
  ajoutProjetTouched = true;
  const box = $('#carte-ajout-projet');
  ouvrirAjoutProjet(box ? box.hidden : true, true);
});
$('#btn-fermer-ajout-projet')?.addEventListener('click', () => {
  ajoutProjetTouched = true;
  ouvrirAjoutProjet(false, false);
});
async function ajouterProjetsPermanents(btn, demarrer) {
  // Several folders at once: separated by ";" or new lines (link name is then automatic for each).
  const dossiers = ($('#perm-dos').value || '').split(/[;\r\n]+/).map(s => s.trim().replace(/^"|"$/g, '')).filter(Boolean);
  const slug = dossiers.length > 1 ? '' : ($('#perm-slug').value || '').trim();
  await avecChargement(btn, async () => {
    try {
      let ok = 0; const erreurs = [];
      let dernier = null;
      for (const dossier of dossiers.length ? dossiers : ['']) {
        dernier = await api('action', { nom: 'ajouter-permanente', dossier, slug, demarrer: !!demarrer, autostart: true });
        if (dernier.ok) ok++; else erreurs.push(`${dossier || '—'} (${dernier.message})`);
      }
      if (dossiers.length > 1) toast(t('ui.perm.batch_done', { ok, ko: erreurs.length, err: erreurs.join(', ') || '—' }), erreurs.length > 0);
      else toast(dernier.message, !dernier.ok);
      if (erreurs.length === 0) {
        $('#perm-dos').value = '';
        $('#perm-slug').value = '';
        $('#perm-slug').dataset.auto = '1';
        ajoutProjetTouched = true;
        ouvrirAjoutProjet(false, false);
      }
      await sonder();
    } catch (e) { toast(e.message, true); }
  });
}
if ($('#btn-ajouter-demarrer-perm')) {
  $('#btn-ajouter-demarrer-perm').addEventListener('click', ev => ajouterProjetsPermanents(ev.currentTarget, true));
}
if ($('#btn-ajouter-perm')) {
  $('#btn-ajouter-perm').addEventListener('click', ev => ajouterProjetsPermanents(ev.currentTarget, false));
}

// ---- Window state ----
const memoriser = corps => api('memoire', corps).catch(e => toast(t('ui.msg.memory_failed', { err: e.message }), true));
$('#perm-dos')?.addEventListener('change', () => {
  const val = ($('#perm-dos').value || '').trim();
  if (val) memoriser({ dossier: val });
  const courant = val.toLowerCase();
  for (const p of document.querySelectorAll('.puce-dossier-wrap')) p.classList.toggle('actif', (p.title || '').trim().toLowerCase() === courant);
});
let fenetreMinuteur;
const noterFenetre = () => { clearTimeout(fenetreMinuteur); fenetreMinuteur = setTimeout(() => memoriser({ fenetre: { largeur: outerWidth, hauteur: outerHeight, x: screenX, y: screenY } }), 800); };
if (!NATIVE_MODE) {
  addEventListener('resize', noterFenetre);
  let derniereplace = `${screenX},${screenY}`;
  setInterval(() => { if (document.hidden) return; const p = `${screenX},${screenY}`; if (p !== derniereplace) { derniereplace = p; noterFenetre(); } }, 2500);
}

// ---- Settings (grouped cards + instant search) ----
function champ(c) {
  let el;
  if (c.type === 'oui-non') { el = Object.assign(document.createElement('input'), { type: 'checkbox', checked: c.valeur === 'True' }); el.className = 'interrupteur'; }
  else if (c.type === 'choix') { el = document.createElement('select'); for (const o of c.choix) el.add(new Option(o.l, o.v, false, o.v === c.valeur)); }
  else if (c.type === 'texte-long') { el = Object.assign(document.createElement('textarea'), { rows: 3, value: c.valeur || '' }); el.className = 'champ-texte-long'; }
  else { el = Object.assign(document.createElement('input'), { type: c.type === 'nombre' ? 'number' : 'text', value: c.valeur }); if (c.type === 'nombre') { el.min = c.min; el.max = c.max; } }
  el.dataset.cle = c.k; el.dataset.type = c.type; el.id = 'c-' + c.k.replace(/\W/g, '_');
  return el;
}
const SETTINGS_GROUP_META = {
  'cfg.group.connection': { cat: 'security', order: 21 },
  'cfg.group.security': { cat: 'security', order: 22 },
  'cfg.group.sandbox': { cat: 'sandbox', order: 30 },
  'cfg.group.rules': { cat: 'integrations', order: 40 },
  'cfg.group.auto': { cat: 'system', order: 50 },
};
const SETTINGS_CAT_META = {
  general: { ico: '🔔', titleKey: 'ui.settings.cat_general', descKey: 'ui.settings.cat_desc_general' },
  security: { ico: '🛡', titleKey: 'ui.settings.cat_security', descKey: 'ui.settings.cat_desc_security' },
  sandbox: { ico: '📦', titleKey: 'ui.settings.cat_sandbox', descKey: 'ui.settings.cat_desc_sandbox' },
  integrations: { ico: '🔌', titleKey: 'ui.settings.cat_integrations', descKey: 'ui.settings.cat_desc_integrations' },
  system: { ico: '💾', titleKey: 'ui.settings.cat_system', descKey: 'ui.settings.cat_desc_system' },
  diagnostics: { ico: '🩺', titleKey: 'ui.settings.cat_diagnostics', descKey: 'ui.settings.cat_desc_diagnostics' },
  all: { ico: '☰', titleKey: 'ui.settings.cat_all', descKey: 'ui.settings.cat_desc_all' },
  danger: { ico: '⚠', titleKey: 'ui.settings.cat_danger', descKey: 'ui.settings.cat_desc_danger' },
};
const SETTINGS_DANGER_KEYS = new Set([
  'easy:skipJail',
  'easy:rules.allowSecretFiles',
  'easy:rules.allowUnsafeHostGit',
  'easy:allowOauth',
]);
const STATIC_SETTINGS_CARDS = [
  { id: 'carte-notifications', cat: 'general', globalOnly: true },
  { id: 'carte-apparence', cat: 'general', globalOnly: true },
  { id: 'carte-profils-rapides', cat: 'security', globalOnly: false, hideOnOnlyOv: true },
  { id: 'carte-confort', cat: 'security', globalOnly: false, hideOnOnlyOv: true },
  { id: 'carte-mcp-externes', cat: 'integrations', globalOnly: false, ovType: 'mcp' },
  { id: 'carte-lsp-serveurs', cat: 'integrations', globalOnly: false, ovType: 'lsp' },
  { id: 'carte-taches-hote', cat: 'integrations', globalOnly: false, ovType: 'tasks' },
  { id: 'carte-maintenance', cat: 'system', globalOnly: true },
  { id: 'carte-dossier-config', cat: 'system', globalOnly: true },
  { id: 'carte-mises-a-jour', cat: 'diagnostics', globalOnly: true },
  { id: 'carte-debug', cat: 'diagnostics', globalOnly: true },
  { id: 'carte-credits', cat: 'diagnostics', globalOnly: true },
  { id: 'carte-factory-reset', cat: 'danger', globalOnly: true },
];
function getEffectiveSettingsCategory() {
  if (!SETTINGS_VALID_CATS.has(settingsCategory)) settingsCategory = 'general';
  if (reglagesProjet && SETTINGS_GLOBAL_ONLY_CATS.has(settingsCategory)) return 'security';
  return settingsCategory;
}
function majEnteteCategorieReglages(activeCat, crossCat) {
  const head = $('#reglages-cat-head');
  if (!head) return;
  head.hidden = !!crossCat;
  if (crossCat) return;
  const meta = SETTINGS_CAT_META[activeCat] || SETTINGS_CAT_META.general;
  if ($('#reglages-cat-ico')) $('#reglages-cat-ico').textContent = meta.ico;
  if ($('#reglages-cat-title')) $('#reglages-cat-title').textContent = t(meta.titleKey);
  if ($('#reglages-cat-desc')) $('#reglages-cat-desc').textContent = t(meta.descKey);
  head.dataset.cat = activeCat;
}
function majNavigationReglages(catOverrides = null, crossCat = false) {
  const nav = $('#reglages-nav');
  if (!nav) return;
  const activeCat = getEffectiveSettingsCategory();
  nav.classList.toggle('is-searching', !!crossCat);
  for (const el of nav.querySelectorAll('[data-cat-global="1"]')) {
    el.hidden = !!reglagesProjet;
  }
  for (const btn of nav.querySelectorAll('.reglages-nav-btn[data-reg-cat]')) {
    const cat = btn.dataset.regCat;
    const hideForProj = !!reglagesProjet && btn.dataset.catGlobal === '1';
    btn.hidden = hideForProj;
    btn.setAttribute('aria-selected', String(!crossCat && cat === activeCat));
  }
  majEnteteCategorieReglages(activeCat, crossCat);
  if (catOverrides) {
    for (const pill of nav.querySelectorAll('[data-cat-ov]')) {
      const cat = pill.dataset.catOv;
      const n = Number(catOverrides[cat] || 0);
      pill.hidden = !reglagesProjet || n <= 0;
      if (n > 0) pill.textContent = String(n);
    }
  }
}
function selectSettingsCategory(cat, opts = {}) {
  if (!SETTINGS_VALID_CATS.has(cat)) return;
  if (reglagesProjet && SETTINGS_GLOBAL_ONLY_CATS.has(cat)) cat = 'security';
  settingsCategory = cat;
  localStorage.setItem('settings_cat', cat);
  if (opts.clearSearch) {
    if ($('#filtre-reglages')) $('#filtre-reglages').value = '';
    if (filtreModifiesSeulement) {
      filtreModifiesSeulement = false;
      if ($('#cb-filtre-modifies')) $('#cb-filtre-modifies').checked = false;
    }
  }
  if (cat !== 'all') {
    for (const d of document.querySelectorAll(`#formulaire details.groupe-reglages[data-reg-cat="${cat}"]`)) {
      d.open = true;
    }
    if (cat === 'system') {
      const dd = $('#carte-dossier-config');
      if (dd) dd.open = true;
      if (typeof chargerDataDirUI === 'function') chargerDataDirUI().catch(() => {});
    } else if (cat === 'diagnostics') {
      const upd = $('#carte-mises-a-jour');
      const dbg = $('#carte-debug');
      if (upd) upd.open = true;
      if (dbg) dbg.open = true;
      if (typeof chargerDebugUI === 'function') chargerDebugUI().catch(() => {});
    } else if (cat === 'danger') {
      const fr = $('#carte-factory-reset');
      if (fr) fr.open = true;
    }
  }
  filtrerReglages();
  if (opts.scrollTop !== false) {
    const pan = $('[data-panneau="reglages"]');
    if (pan) pan.scrollTop = 0;
  }
}
function construireSautsReglages() {
  majNavigationReglages();
}
function estChampMasqueParContexte(cle, moteur, tunnel) {
  const eng = (moteur || 'docker').toLowerCase();
  const tun = (tunnel || 'cloudflare').toLowerCase();
  if (cle === 'easy:portFunnel') return tun !== 'funnel';
  if (cle === 'bac:binaireConteneur') return eng !== 'custom';
  if (cle === 'bac:wslDistro') return eng !== 'wsl-bwrap';
  if (cle === 'bac:wslReseau') return eng !== 'wsl-bwrap' && eng !== 'bwrap';
  if (['bac:image', 'bac:cpus', 'bac:memoire', 'bac:conteneurTravail', 'bac:conteneurGarde', 'bac:volumeCaches'].includes(cle)) {
    return !['docker', 'podman', 'nerdctl', 'custom', 'auto'].includes(eng);
  }
  if (['bac:port', 'bac:dossierTravail', 'bac:outils', 'bac:autoriserReseauLocal'].includes(cle)) {
    return eng === 'none';
  }
  return false;
}
function majBoutonsNiveauReglages() {
  const isAll = settingsView === 'all';
  $('#btn-reglages-essentiel')?.setAttribute('aria-pressed', String(!isAll));
  $('#btn-reglages-tous')?.setAttribute('aria-pressed', String(isAll));
}
function filtrerReglages() {
  const q = ($('#filtre-reglages').value || '').trim().toLowerCase();
  const onlyOv = !!reglagesProjet && filtreModifiesSeulement;
  const crossCat = !!q || onlyOv;
  const activeCat = getEffectiveSettingsCategory();
  const moteurCourant = ($('#c-bac_moteur')?.value || configuredSandboxEngine || 'docker').trim();
  const tunnelCourant = ($('#c-easy_tunnel')?.value || configuredTunnel || 'cloudflare').trim();
  majBoutonsNiveauReglages();
  let visibles = 0;
  let hiddenAdvancedCount = 0;
  const catOverrides = { security: 0, sandbox: 0, integrations: 0, all: 0 };
  for (const g of $('#formulaire').querySelectorAll('.groupe-reglages')) {
    const titre = (g.dataset.groupe || '').toLowerCase();
    const gCat = g.dataset.regCat || 'security';
    const inActiveCat = crossCat || activeCat === 'all' || gCat === activeCat;
    let dansGroupe = 0, ovDansGroupe = 0, advHiddenInGroup = 0;
    for (const l of g.querySelectorAll('.ligne')) {
      const cle = l.dataset.cle || '';
      const niveau = l.dataset.niveau || 'essentiel';
      const masqueCtx = estChampMasqueParContexte(cle, moteurCourant, tunnelCourant);
      const matchText = !q || titre.includes(q) || (l.dataset.recherche || '').includes(q);
      const matchOv = !onlyOv || l.dataset.overridden === '1';
      const matchNiveau = !!q || onlyOv || settingsView === 'all' || niveau === 'essentiel';
      if (!crossCat && settingsView === 'essential' && niveau !== 'essentiel' && !masqueCtx) {
        advHiddenInGroup++;
      }
      const ok = matchText && matchOv && matchNiveau && (!!q || !masqueCtx);
      l.hidden = !ok;
      if (ok) dansGroupe++;
      if (l.dataset.overridden === '1') ovDansGroupe++;
    }
    if (catOverrides[gCat] !== undefined) catOverrides[gCat] += ovDansGroupe;
    catOverrides.all += ovDansGroupe;
    const cptEl = g.querySelector('summary .compte-pill');
    if (cptEl) cptEl.textContent = String(dansGroupe);
    const ovEl = g.querySelector('summary .groupe-ov-pill');
    if (ovEl) {
      ovEl.hidden = !reglagesProjet || ovDansGroupe === 0;
      if (ovDansGroupe > 0) ovEl.textContent = t('ui.settings.group_overrides_badge', { count: ovDansGroupe });
    }
    g.classList.toggle('has-overrides', !!reglagesProjet && ovDansGroupe > 0);
    const hasEnvBox = g.dataset.groupeCle === 'cfg.group.sandbox' && !onlyOv && !q;
    const showGroup = inActiveCat && (dansGroupe > 0 || hasEnvBox);
    g.hidden = !showGroup;
    if (showGroup) {
      visibles += dansGroupe || (hasEnvBox ? 1 : 0);
      if (q || onlyOv) g.open = true;
    }
    if (inActiveCat) hiddenAdvancedCount += advHiddenInGroup;
  }
  const mcpOvCount = reglagesProjet ? mcpServersListe.filter(s => !s.inherited).length : 0;
  const lspOvCount = reglagesProjet ? lspServersListe.filter(s => !s.inherited).length : 0;
  const taskOvCount = reglagesProjet ? hostTasksListe.filter(tk => !tk.inherited).length : 0;
  catOverrides.integrations += mcpOvCount + lspOvCount + taskOvCount;
  catOverrides.all += mcpOvCount + lspOvCount + taskOvCount;

  for (const card of STATIC_SETTINGS_CARDS) {
    const el = $('#' + card.id);
    if (!el) continue;
    if (reglagesProjet && card.globalOnly) {
      el.hidden = true;
      continue;
    }
    if (onlyOv && card.hideOnOnlyOv) {
      el.hidden = true;
      continue;
    }
    if (onlyOv && card.ovType === 'mcp') {
      const hasProjMcp = mcpOvCount > 0;
      el.hidden = !hasProjMcp;
      if (hasProjMcp) { visibles++; if (el.tagName === 'DETAILS') el.open = true; }
      continue;
    }
    if (onlyOv && card.ovType === 'lsp') {
      const hasProjLsp = lspOvCount > 0;
      el.hidden = !hasProjLsp;
      if (hasProjLsp) { visibles++; if (el.tagName === 'DETAILS') el.open = true; }
      continue;
    }
    if (onlyOv && card.ovType === 'tasks') {
      const hasProjTask = taskOvCount > 0;
      el.hidden = !hasProjTask;
      if (hasProjTask) { visibles++; if (el.tagName === 'DETAILS') el.open = true; }
      continue;
    }
    const inActiveCat = crossCat || activeCat === 'all' || card.cat === activeCat;
    const match = !q || (el.textContent || '').toLowerCase().includes(q);
    const show = inActiveCat && match;
    el.hidden = !show;
    if (show) {
      visibles++;
      if (q && el.tagName === 'DETAILS') el.open = true;
    }
  }

  const searchBanner = $('#reglages-search-banner');
  if (searchBanner) {
    searchBanner.hidden = !crossCat;
    if (crossCat && $('#reglages-search-txt')) {
      $('#reglages-search-txt').textContent = q
        ? t('ui.settings.search_all_notice', { count: visibles })
        : t('ui.settings.only_ov_notice', { count: visibles });
    }
  }
  const advBanner = $('#reglages-advanced-banner');
  if (advBanner) {
    const showAdv = !crossCat && settingsView === 'essential' && hiddenAdvancedCount > 0;
    advBanner.hidden = !showAdv;
    if (showAdv && $('#reglages-adv-txt')) {
      $('#reglages-adv-txt').textContent = t('ui.settings.advanced_hidden_hint', { count: hiddenAdvancedCount });
    }
  }
  majNavigationReglages(catOverrides, crossCat);
  const visibleDetailsCount = document.querySelectorAll('[data-panneau="reglages"] details.groupe-reglages:not([hidden])').length;
  const showExpandBtns = visibleDetailsCount >= 2;
  if ($('#btn-reglages-deplier')) $('#btn-reglages-deplier').hidden = !showExpandBtns;
  if ($('#btn-reglages-replier')) $('#btn-reglages-replier').hidden = !showExpandBtns;
  $('#reglages-vide').hidden = visibles > 0;
}
$('#filtre-reglages').addEventListener('input', filtrerReglages);
$('#filtre-reglages').addEventListener('keydown', e => {
  if (e.key === 'Escape' && e.currentTarget.value) {
    e.currentTarget.value = '';
    filtrerReglages();
  }
});

function construireListeDossiersMap(c, ligne) {
  let map = {};
  try { const parsed = JSON.parse(c.valeur || '{}'); if (parsed && typeof parsed === 'object') map = parsed; } catch {}
  const wrap = Object.assign(document.createElement('div'), { className: 'dossiers-map-wrap' });
  const liste = Object.assign(document.createElement('div'), { className: 'liste-dossiers-map' });
  const vide = Object.assign(document.createElement('p'), { className: 'doux dossiers-map-vide', textContent: t('ui.settings.read_folders_empty') });
  const hidden = Object.assign(document.createElement('input'), { type: 'hidden', value: JSON.stringify(map) });
  hidden.dataset.cle = c.k; hidden.dataset.type = c.type; hidden.id = 'c-' + c.k.replace(/\W/g, '_');

  let envoye = hidden.value;
  const syncEtSauver = () => {
    if (formulaireEnCours) return;
    const out = {};
    for (const row of liste.querySelectorAll('.item-dossier-map')) {
      const a = row.querySelector('.input-alias').value.trim();
      const p = row.querySelector('.input-chemin').value.trim();
      if (a && p) out[a] = p;   // a half-typed row waits; it must not hold back the others
    }
    vide.hidden = liste.children.length > 0;
    const json = JSON.stringify(out);
    if (json === envoye) return;
    hidden.value = envoye = json;
    enregistrerChamp(hidden, ligne).then(ok => { if (!ok && envoye === json) envoye = null; });   // refused: leaving a field tries again
  };

  const ajouterLigne = (alias = '', chemin = '', focus = false) => {
    const row = Object.assign(document.createElement('div'), { className: 'item-dossier-map' });
    const aliasWrap = Object.assign(document.createElement('div'), { className: 'alias-wrap' });
    aliasWrap.append(Object.assign(document.createElement('span'), { className: 'alias-prefix', textContent: '@' }));
    const inAlias = Object.assign(document.createElement('input'), {
      type: 'text', className: 'input-alias', value: alias,
      placeholder: t('ui.settings.alias_placeholder'), autocomplete: 'off', spellcheck: false
    });
    aliasWrap.append(inAlias);
    const inChemin = Object.assign(document.createElement('input'), {
      type: 'text', className: 'input-chemin', value: chemin,
      placeholder: t('ui.settings.path_placeholder'), autocomplete: 'off', spellcheck: false
    });
    const btnBrowse = Object.assign(document.createElement('button'), { type: 'button', textContent: t('ui.launch.browse') });
    btnBrowse.addEventListener('click', () => parcourirVers(btnBrowse, inChemin, 'dossier'));
    const btnDel = Object.assign(document.createElement('button'), {
      type: 'button', className: 'btn-suppr-dossier', textContent: '✕', title: t('ui.settings.remove_folder')
    });
    btnDel.addEventListener('click', () => { row.remove(); syncEtSauver(); });
    for (const ev of ['change', 'blur']) {
      inAlias.addEventListener(ev, syncEtSauver);
      inChemin.addEventListener(ev, syncEtSauver);
    }
    row.append(aliasWrap, inChemin, btnBrowse, btnDel);
    liste.append(row);
    vide.hidden = true;
    if (focus) inAlias.focus();
  };

  for (const [alias, chemin] of Object.entries(map)) {
    if (alias && chemin) ajouterLigne(alias, String(chemin), false);
  }
  vide.hidden = liste.children.length > 0;

  const btnAdd = Object.assign(document.createElement('button'), {
    type: 'button', className: 'mini-btn btn-ajout-dossier', textContent: t('ui.settings.add_folder')
  });
  btnAdd.addEventListener('click', () => ajouterLigne('', '', true));
  wrap.append(hidden, vide, liste, btnAdd);
  return wrap;
}

let sectionsRepliees = (() => { try { return JSON.parse(localStorage.getItem('sections_repliees') || 'null'); } catch { return null; } })();
const champsEnCoursEdition = new Set();
function majBandeauNonEnregistre() {
  if ($('#bandeau-non-enregistre')) $('#bandeau-non-enregistre').hidden = champsEnCoursEdition.size === 0;
}
const sectionsParDefaut = new Set();   // folded until the user decides
function garderPliage(liste) {
  sectionsRepliees = liste;
  localStorage.setItem('sections_repliees', JSON.stringify(liste));
  garderPreference('prefs', { collapsedSections: liste });
}

let formulaireEnCours = false;   // the form is being rebuilt: removing a focused field makes the browser fire its events
// Rows holding text not saved yet, by setting key: a rebuild puts them back as they are.
function lignesEnSaisie(f) {
  const gardees = new Map();
  for (const l of f.querySelectorAll('.ligne')) {
    const partielle = [...l.querySelectorAll('.item-dossier-map')].some(r => !r.querySelector('.input-alias').value.trim() || !r.querySelector('.input-chemin').value.trim());
    const dossierFocus = l.contains(document.activeElement) && document.activeElement.matches('.input-alias, .input-chemin');
    if (champsEnCoursEdition.has(l.dataset.cle) || partielle || dossierFocus) gardees.set(l.dataset.cle, l);
  }
  return gardees;
}
function construireFormulaire(champs) {
  const f = $('#formulaire'), portee = reglagesProjet || '';
  const gardees = f.dataset.portee === portee ? lignesEnSaisie(f) : new Map();
  const actif = f.contains(document.activeElement) ? document.activeElement : null;
  const actifId = f.dataset.portee === portee && actif ? actif.id : '';
  const selection = actif && typeof actif.selectionStart === 'number' ? [actif.selectionStart, actif.selectionEnd] : null;
  formulaireEnCours = true;
  try { remplirFormulaire(f, champs, portee, gardees); } finally { formulaireEnCours = false; }
  const cible = actif && actif.isConnected ? actif : (actifId ? document.getElementById(actifId) : null);
  if (cible) {
    cible.focus({ preventScroll: true });
    if (selection) { try { cible.setSelectionRange(...selection); } catch {} }
  }
}
function remplirFormulaire(f, champs, portee, gardees) {
  f.replaceChildren();
  f.dataset.portee = portee;
  for (const cle of [...champsEnCoursEdition]) if (!gardees.has(cle)) champsEnCoursEdition.delete(cle);
  majBandeauNonEnregistre();
  // The kept row shows the fresh badges around the text being typed.
  const poserLigne = (carte, l) => {
    const g = gardees.get(l.dataset.cle);
    if (g) {
      g.classList.toggle('est-surcharge', l.classList.contains('est-surcharge'));
      g.dataset.overridden = l.dataset.overridden;
      g.querySelector('label')?.replaceWith(l.querySelector('label'));
    }
    carte.append(g || l);
  };
  const findVal = k => (champs.find(x => x.k === k) || {}).valeur;
  if (!reglagesProjet) {
    configuredSandboxEngine = findVal('bac:moteur') || configuredSandboxEngine;
    configuredCustomCli = findVal('bac:binaireConteneur') ?? configuredCustomCli;
    configuredTunnel = findVal('easy:tunnel') || configuredTunnel;
    configuredTrustMode = findVal('easy:trustMode') || configuredTrustMode;
  }
  const hasCustomCollapse = Array.isArray(sectionsRepliees);
  const collapsedSet = new Set(hasCustomCollapse ? sectionsRepliees : []);
  let groupe = '', carte = null, countPill = null, count = 0;
  for (const c of champs) {
    if (c.groupe !== groupe) {
      if (countPill) countPill.textContent = String(count);
      groupe = c.groupe;
      count = 0;
      const gKey = (c.groupeCle || c.k.split(':')[0] || '') + ':' + groupe;
      const isAdvancedDefault = c.groupeCle === 'cfg.group.rules' || c.groupeCle === 'cfg.group.auto';
      if (isAdvancedDefault) sectionsParDefaut.add(gKey);
      const shouldOpen = !(hasCustomCollapse ? collapsedSet : sectionsParDefaut).has(gKey);
      carte = Object.assign(document.createElement('details'), { className: 'carte groupe-reglages', open: shouldOpen });
      carte.dataset.groupe = groupe;
      if (c.groupeCle) carte.dataset.groupeCle = c.groupeCle;
      const gMeta = SETTINGS_GROUP_META[c.groupeCle] || { cat: 'security', order: 25 };
      carte.dataset.regCat = gMeta.cat;
      carte.style.order = String(gMeta.order);
      const sum = document.createElement('summary');
      sum.append(Object.assign(document.createElement('h2'), { textContent: groupe }));
      countPill = Object.assign(document.createElement('span'), { className: 'compte-pill', textContent: '0' });
      sum.append(countPill);
      const ovPill = Object.assign(document.createElement('span'), { className: 'groupe-ov-pill', hidden: true });
      sum.append(ovPill);
      carte.append(sum);
      if (c.groupeAide) {
        carte.append(Object.assign(document.createElement('p'), { className: 'doux groupe-aide', textContent: c.groupeAide }));
      }
      if (c.groupeCle === 'cfg.group.sandbox') {
        const envBox = Object.assign(document.createElement('div'), { className: 'sandbox-env-box', id: 'sandbox-env-box' });
        carte.append(envBox);
      }
      carte.addEventListener('toggle', e => {
        const { open } = e.currentTarget;   // `carte` is the last section by then
        const cur = new Set(Array.isArray(sectionsRepliees) ? sectionsRepliees : sectionsParDefaut);
        if (open === !cur.has(gKey)) return;   // drawn that way: nobody folded or opened it
        if (open) cur.delete(gKey);
        else cur.add(gKey);
        garderPliage([...cur]);
      });
      f.append(carte);
    }
    count++;
    const l = document.createElement('div'); l.className = 'ligne';
    l.dataset.cle = c.k;
    l.dataset.portee = portee;
    l.dataset.niveau = c.niveau || 'essentiel';
    l.dataset.recherche = `${c.libelle} ${c.aide} ${c.k}`.toLowerCase();
    const estSurcharge = !!reglagesProjet && !!c.overridden;
    l.dataset.overridden = estSurcharge ? '1' : '0';
    if (estSurcharge) l.classList.add('est-surcharge');
    const ajouterBadgesPortee = (libEl) => {
      if (!reglagesProjet) return;
      if (estSurcharge) {
        libEl.append(Object.assign(document.createElement('span'), {
          className: 'badge-surcharge',
          textContent: t('ui.settings.badge_overridden')
        }));
        if (c.defautGlobal !== undefined && c.type !== 'dossiers-map') {
          const defTxt = String(c.defautGlobal || '—').slice(0, 28);
          libEl.append(Object.assign(document.createElement('span'), {
            className: 'badge-global-ref',
            textContent: t('ui.settings.global_default_val', { val: defTxt }),
            title: String(c.defautGlobal || '')
          }));
        }
        const bReset = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'mini-btn btn-reset-champ',
          textContent: t('ui.settings.reset_field'),
          title: t('ui.settings.reset_field_title')
        });
        bReset.addEventListener('click', (ev) => {
          ev.preventDefault();
          avecChargement(bReset, async () => {
            const scrollSnap = getScrollPanneauActif();
            const r = await api('reglages', { _project: reglagesProjet, _resetKey: c.k }).catch(e => ({ ok: false, erreurs: [e.message] }));
            if (r.ok) { etatSauve('✓ ' + r.message); await chargerConfig(); restaurerScrollPanneau(scrollSnap); sonder(); }
            else toast((r.erreurs || [r.message]).join(' — '), true);
          });
        });
        libEl.append(bReset);
      } else {
        libEl.append(Object.assign(document.createElement('span'), {
          className: 'badge-herite',
          textContent: t('ui.settings.badge_inherited')
        }));
      }
    };
    if (c.type === 'dossiers-map') {
      l.classList.add('ligne-dossiers-map');
      const lib = Object.assign(document.createElement('label'), { textContent: c.libelle });
      ajouterBadgesPortee(lib);
      const widget = construireListeDossiersMap(c, l);
      l.append(lib, widget);
      l.append(Object.assign(document.createElement('p'), { className: 'aide doux', textContent: c.aide }));
      l.append(Object.assign(document.createElement('p'), { className: 'erreur-champ', hidden: true }));
      poserLigne(carte, l);
      continue;
    }
    const lib = Object.assign(document.createElement('label'), { textContent: c.libelle }); const el = champ(c); lib.htmlFor = el.id;
    if (c.type === 'oui-non') {
      l.classList.add('ligne-toggle');
      if (SETTINGS_DANGER_KEYS.has(c.k)) {
        l.classList.add('ligne-danger');
        if (el.checked) l.classList.add('actif');
      }
    }
    if ((c.niveau || 'essentiel') === 'avance') {
      lib.append(Object.assign(document.createElement('span'), {
        className: 'badge-avance',
        textContent: t('ui.settings.badge_advanced')
      }));
    }
    ajouterBadgesPortee(lib);
    if (c.k.startsWith('bac:') && !c.k.startsWith('bac:superviseur.')) {
      lib.append(Object.assign(document.createElement('span'), { className: 'badge-redemarrage', textContent: t('ui.settings.restart_badge'), title: t('ui.settings.restart_hint') }));
    }
    l.append(lib, el);
    if (c.type === 'dossier' || c.type === 'fichier') {
      const p = Object.assign(document.createElement('button'), { type: 'button', textContent: t('ui.launch.browse') });
      p.addEventListener('click', () => parcourirVers(p, el, c.type));
      l.append(p);
    } else l.append(document.createElement('span'));
    l.append(Object.assign(document.createElement('p'), { className: 'aide doux', textContent: c.aide }));
    l.append(Object.assign(document.createElement('p'), { className: 'erreur-champ', hidden: true }));
    if (el.type !== 'checkbox' && el.tagName !== 'SELECT') {
      el.addEventListener('input', () => { champsEnCoursEdition.add(c.k); majBandeauNonEnregistre(); });
      // A rebuild swallows the field's own `change`: leaving it saves what is still pending.
      el.addEventListener('blur', () => { if (!formulaireEnCours && champsEnCoursEdition.has(c.k)) enregistrerChamp(el, l); });
    }
    el.addEventListener('change', () => {
      if (formulaireEnCours) return;
      if (c.type === 'oui-non' && SETTINGS_DANGER_KEYS.has(c.k)) {
        l.classList.toggle('actif', el.checked);
      }
      enregistrerChamp(el, l);
    });
    poserLigne(carte, l);
  }
  if (countPill) countPill.textContent = String(count);
  rendreDiagnosticMoteurs('#sandbox-env-box', false);
  construireSautsReglages();
  filtrerReglages();
}

// ---- Auto-save ----
function etatSauve(texte, erreur = false) { const s = $('#sauve'); s.textContent = texte; s.dataset.type = erreur ? 'erreur' : 'ok'; }
async function enregistrerChamp(el, ligne) {
  const err = ligne.querySelector('.erreur-champ');
  const projet = ligne.dataset.portee || '';   // the scope this row was built for, not the one on screen when the answer comes
  const nonEnregistre = () => { if (el.type !== 'hidden') { champsEnCoursEdition.add(el.dataset.cle); majBandeauNonEnregistre(); } };
  champsEnCoursEdition.delete(el.dataset.cle);
  majBandeauNonEnregistre();
  etatSauve(t('ui.settings.saving'));
  try {
    const val = el.type === 'checkbox' ? (el.checked ? 'True' : 'False') : el.value;
    const body = { [el.dataset.cle]: val };
    if (projet) body._project = projet;
    const r = await api('reglages', body);
    err.hidden = r.ok; ligne.classList.toggle('refuse', !r.ok);
    if (r.ok) {
      etatSauve('✓ ' + r.message + ' (' + new Date().toLocaleTimeString().slice(0, 5) + ')');
      if (!projet) {
        if (el.dataset.cle === 'bac:moteur') configuredSandboxEngine = val;
        if (el.dataset.cle === 'bac:binaireConteneur') configuredCustomCli = val;
        if (el.dataset.cle === 'easy:tunnel') configuredTunnel = val;
        if (el.dataset.cle === 'easy:trustMode') configuredTrustMode = val;
      }
      if (el.dataset.cle === 'bac:moteur' || el.dataset.cle === 'easy:tunnel') {
        filtrerReglages();
        majBandeauSansDocker();
        rendreDiagnosticMoteurs('#sandbox-env-box', false);
      }
      if (projet) {
        const scrollSnap = getScrollPanneauActif();
        await chargerConfig();
        restaurerScrollPanneau(scrollSnap);
      }
      sonder();
      return true;
    } else { nonEnregistre(); err.textContent = (r.erreurs || [r.message]).join(' — '); etatSauve(t('ui.settings.save_error'), true); }
  } catch (e) { nonEnregistre(); etatSauve(t('ui.settings.save_failed', { err: e.message }), true); }
  return false;
}

// ---- Prefs sync, Host Tasks, GitHub Releases Updater, Integrate & Shortcuts ----
// The system reduced-motion setting applies without a reload (same effect as the Studio setting).
MQ_MOUVEMENT_REDUIT.addEventListener?.('change', () => { try { appliquerPrefsUI(); } catch { /* DOM not ready */ } });
function appliquerPrefsUI() {
  ANIME = !animationsReduites && !MQ_MOUVEMENT_REDUIT.matches;
  document.body.classList.toggle('densite-compacte', densiteCompacte);
  // The class mirrors the effective state (Studio setting OR system): a single CSS path (see "Motion policy").
  document.body.classList.toggle('animations-reduites', !ANIME);
  if ($('#btn-densite-confort')) $('#btn-densite-confort').setAttribute('aria-pressed', String(!densiteCompacte));
  if ($('#btn-densite-compact')) $('#btn-densite-compact').setAttribute('aria-pressed', String(densiteCompacte));
  if ($('#ed-reduced-motion')) $('#ed-reduced-motion').checked = !!animationsReduites;
  if ($('#set-reduced-motion')) $('#set-reduced-motion').checked = !!animationsReduites;
  if ($('#ed-notif-sound')) $('#ed-notif-sound').checked = !!notifsActives;
  if ($('#set-notif-sound')) $('#set-notif-sound').checked = !!notifsActives;
  if ($('#ed-confirm-destructive')) $('#ed-confirm-destructive').checked = !!confirmDestructive;
  if ($('#set-confirm-destructive')) $('#set-confirm-destructive').checked = !!confirmDestructive;
  if ($('#ed-notif-ask')) {
    $('#ed-notif-ask').checked = !!notifAgentAsk;
    $('#ed-notif-ask').disabled = !notifsActives;
  }
  if ($('#set-notif-ask')) {
    $('#set-notif-ask').checked = !!notifAgentAsk;
    $('#set-notif-ask').disabled = !notifsActives;
  }
  if ($('#ed-idle-alert-min')) {
    $('#ed-idle-alert-min').value = String(agentIdleAlertMin);
    $('#ed-idle-alert-min').disabled = !notifsActives;
  }
  if ($('#set-idle-alert-min')) {
    $('#set-idle-alert-min').value = String(agentIdleAlertMin);
    $('#set-idle-alert-min').disabled = !notifsActives;
  }
  for (const r of document.querySelectorAll('.notif-sub-row')) {
    r.classList.toggle('est-desactive', !notifsActives);
  }
  if ($('#row-set-notif-ask')) {
    $('#row-set-notif-ask').classList.toggle('ligne-info', true);
    $('#row-set-notif-ask').classList.toggle('actif', !!notifsActives && !!notifAgentAsk);
  }
  if ($('#toggle-curseur')) $('#toggle-curseur').checked = !!voirCurseur;
  if ($('#agent-curseurs')) $('#agent-curseurs').hidden = !voirCurseur;
  if ($('#tri-projets')) $('#tri-projets').value = projTri;
  if (typeof appliquerProjLayoutUI === 'function') appliquerProjLayoutUI();
}

function afficherTachesHote() {
  const cont = $('#liste-taches-hote');
  if ($('#taches-hote-compte')) $('#taches-hote-compte').textContent = String(hostTasksListe.length);
  if (!cont) return;
  if (!hostTasksListe.length) {
    cont.replaceChildren(Object.assign(document.createElement('p'), { className: 'doux', textContent: t('ui.settings.tasks_empty') }));
    return;
  }
  cont.replaceChildren(...hostTasksListe.map(task => {
    const box = Object.assign(document.createElement('div'), { className: 'tache-hote-item' });
    const row = Object.assign(document.createElement('div'), { className: 'tache-hote-row' });
    const info = Object.assign(document.createElement('div'), { className: 'tache-hote-info' });
    const nm = Object.assign(document.createElement('strong'), { textContent: task.name });
    const cmd = Object.assign(document.createElement('code'), { textContent: `${task.program}${task.args ? ' ' + task.args : ''}` });
    const pol = Object.assign(document.createElement('span'), { className: 'badge-mode', textContent: task.policy === 'auto' ? 'auto' : 'ask' });
    info.append(nm, cmd, pol);
    if (reglagesProjet) {
      const originKey = task.inherited ? 'ui.settings.task_inherited' : (task.overridden ? 'ui.settings.task_overridden' : 'ui.settings.task_project');
      info.append(Object.assign(document.createElement('span'), {
        className: task.inherited ? 'badge-herite' : 'badge-surcharge',
        textContent: t(originKey)
      }));
    }
    const acts = Object.assign(document.createElement('div'), { className: 'tache-hote-actions' });
    const outPre = Object.assign(document.createElement('pre'), { className: 'tache-test-out', hidden: true });
    const bTest = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.settings.task_test') });
    bTest.addEventListener('click', () => avecChargement(bTest, async () => {
      const payload = { nom: 'tester-tache', tache: task.name };
      if (reglagesProjet) payload.project = reglagesProjet;
      const r = await api('action', payload).catch(e => ({ ok: false, stderr: e.message }));
      const parts = [];
      if (r.exitCode !== undefined && r.exitCode !== null) parts.push(`exit ${r.exitCode}`);
      if (r.stdout) parts.push(r.stdout.trimEnd());
      if (r.stderr) parts.push(r.stderr.trimEnd());
      if (!parts.length && r.message) parts.push(r.message);
      outPre.textContent = parts.join('\n') || t('ui.settings.no_output');
      outPre.hidden = false;
      toast(r.ok ? `${task.name}: OK` : `${task.name}: ERR`, !r.ok);
    }));
    acts.append(bTest);
    if (!reglagesProjet || !task.inherited) {
      const bDel = Object.assign(document.createElement('button'), {
        type: 'button',
        className: 'mini-btn mini-ico btn-suppr-ico',
        textContent: '✕',
        title: t('ui.settings.task_remove'),
        'aria-label': t('ui.settings.task_remove')
      });
      bDel.addEventListener('click', () => {
        confirmerAction(t('ui.settings.task_remove_confirm', { name: task.name }), () => avecChargement(bDel, async () => {
          const payload = { nom: 'supprimer-tache', tache: task.name };
          if (reglagesProjet) payload.project = reglagesProjet;
          const r = await api('action', payload).catch(e => ({ ok: false, message: e.message }));
          toast(r.message, !r.ok);
          if (r.ok) { await chargerConfig(); sonder(); }
        }));
      });
      acts.append(bDel);
    }
    row.append(info, acts);
    box.append(row, outPre);
    return box;
  }));
}

function afficherServeursLsp() {
  const confEl = $('#liste-lsp-configures');
  const detEl = $('#liste-lsp-detectes');
  if ($('#lsp-srv-compte')) $('#lsp-srv-compte').textContent = String(lspServersListe.length);

  if (confEl) {
    if (!lspServersListe.length) {
      confEl.replaceChildren(Object.assign(document.createElement('p'), { className: 'doux', textContent: t('ui.settings.lsp_empty') }));
    } else {
      confEl.replaceChildren(...lspServersListe.map(srv => {
        const card = Object.assign(document.createElement('div'), {
          className: 'mcp-srv-card' + (!srv.enabled ? ' disabled' : '') + (reglagesProjet && !srv.inherited ? ' est-surcharge' : '')
        });
        const top = Object.assign(document.createElement('div'), { className: 'mcp-srv-top' });
        const ident = Object.assign(document.createElement('div'), { className: 'mcp-srv-ident' });
        ident.append(Object.assign(document.createElement('strong'), { textContent: srv.name }));
        if (Array.isArray(srv.extensions) && srv.extensions.length) {
          ident.append(Object.assign(document.createElement('span'), { className: 'badge-mode', textContent: srv.extensions.join(' ') }));
        }
        if (reglagesProjet) {
          const origKey = srv.inherited ? 'ui.settings.task_inherited' : (srv.overridden ? 'ui.settings.task_overridden' : 'ui.settings.task_project');
          ident.append(Object.assign(document.createElement('span'), {
            className: srv.inherited ? 'badge-herite' : 'badge-surcharge',
            textContent: t(origKey)
          }));
        }

        const acts = Object.assign(document.createElement('div'), { className: 'mcp-srv-acts' });
        const lblEn = Object.assign(document.createElement('label'), { className: 'perm-auto-lbl' });
        const cbEn = Object.assign(document.createElement('input'), { type: 'checkbox', checked: !!srv.enabled });
        cbEn.addEventListener('change', async () => {
          const payload = { nom: 'basculer-lsp', name: srv.name, enabled: cbEn.checked };
          if (reglagesProjet) payload.project = reglagesProjet;
          const r = await api('action', payload).catch(e => ({ ok: false, message: e.message }));
          toast(r.message, !r.ok);
          if (r.ok) { await chargerConfig(); sonder(); }
        });
        lblEn.append(cbEn, Object.assign(document.createElement('span'), { textContent: t('ui.settings.mcp_enabled') }));

        const outPre = Object.assign(document.createElement('pre'), { className: 'mcp-test-out', hidden: true });
        const bTest = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.settings.mcp_test') });
        bTest.addEventListener('click', () => avecChargement(bTest, async () => {
          const payload = { nom: 'tester-lsp', name: srv.name };
          if (reglagesProjet) payload.project = reglagesProjet;
          const r = await api('action', payload).catch(e => ({ ok: false, error: e.message }));
          const msg = r.ok && r.server
            ? t('ui.settings.lsp_test_ok', { name: srv.name, command: r.server.command || srv.command, pid: r.server.pid ?? '-' })
            : (r.error || r.message || 'ERR');
          outPre.textContent = msg;
          outPre.hidden = false;
          toast(msg, !r.ok);
        }));
        acts.append(lblEn, bTest);

        if (!reglagesProjet || !srv.inherited) {
          const isRevert = !!reglagesProjet && !!srv.overridden;
          const bDel = Object.assign(document.createElement('button'), {
            type: 'button',
            className: isRevert ? 'mini-btn' : 'mini-btn mini-ico btn-suppr-ico',
            textContent: isRevert ? t('ui.settings.mcp_revert') : '✕',
            title: isRevert ? t('ui.settings.mcp_revert') : t('ui.settings.mcp_remove'),
            'aria-label': isRevert ? t('ui.settings.mcp_revert') : t('ui.settings.mcp_remove')
          });
          bDel.addEventListener('click', () => {
            const msgKey = isRevert ? 'ui.settings.lsp_revert_confirm' : 'ui.settings.lsp_remove_confirm';
            confirmerAction(t(msgKey, { name: srv.name }), () => avecChargement(bDel, async () => {
              const payload = { nom: 'supprimer-lsp', name: srv.name };
              if (reglagesProjet) payload.project = reglagesProjet;
              const r = await api('action', payload).catch(e => ({ ok: false, message: e.message }));
              toast(r.message, !r.ok);
              if (r.ok) { await chargerConfig(); sonder(); }
            }));
          });
          acts.append(bDel);
        }

        top.append(ident, acts);
        const cmdTxt = [srv.command, ...(srv.args || [])].filter(Boolean).join(' ');
        const cmdEl = Object.assign(document.createElement('code'), { className: 'mcp-srv-cmd', textContent: cmdTxt });
        card.append(top, cmdEl, outPre);
        return card;
      }));
    }
  }

  if (detEl) {
    if (!detectedLspListe.length) {
      detEl.replaceChildren(Object.assign(document.createElement('p'), { className: 'doux', textContent: t('ui.settings.lsp_detected_empty') }));
    } else {
      detEl.replaceChildren(...detectedLspListe.map(d => {
        const card = Object.assign(document.createElement('div'), { className: 'mcp-srv-card mcp-disc-card' });
        const top = Object.assign(document.createElement('div'), { className: 'mcp-srv-top' });
        const ident = Object.assign(document.createElement('div'), { className: 'mcp-srv-ident' });
        ident.append(
          Object.assign(document.createElement('strong'), { textContent: d.name }),
          Object.assign(document.createElement('span'), { className: 'badge-mode', textContent: (d.extensions || []).join(' ') })
        );
        const acts = Object.assign(document.createElement('div'), { className: 'mcp-srv-acts' });
        if (d.alreadyConfigured) {
          acts.append(Object.assign(document.createElement('span'), { className: 'badge-herite', textContent: t('ui.settings.mcp_imported_badge') }));
        } else {
          const bImp = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn principal', textContent: t('ui.settings.lsp_import_btn') });
          bImp.addEventListener('click', () => avecChargement(bImp, async () => {
            const payload = { nom: 'importer-lsp', name: d.name };
            if (reglagesProjet) payload.project = reglagesProjet;
            const r = await api('action', payload).catch(e => ({ ok: false, message: e.message }));
            toast(r.message, !r.ok);
            if (r.ok) { await chargerConfig(); sonder(); }
          }));
          acts.append(bImp);
        }
        top.append(ident, acts);
        const cmdEl = Object.assign(document.createElement('code'), {
          className: 'mcp-srv-cmd',
          textContent: [d.command, ...(d.args || [])].filter(Boolean).join(' ')
        });
        card.append(top, cmdEl);
        return card;
      }));
    }
  }
}

function formaterTestMcp(r) {
  if (!r || !r.ok) return (r && (r.error || r.message)) || t('ui.err.request_failed');
  const header = t('ui.settings.mcp_tools_found', { count: r.count ?? (r.tools ? r.tools.length : 0) });
  const lines = (r.tools || []).map(x => `• ${x.name}${x.description ? ' — ' + x.description : ''}`);
  return [header, ...lines].join('\n');
}

function afficherServeursMcp() {
  const confEl = $('#liste-mcp-configures');
  const discEl = $('#liste-mcp-decouverts');
  const pillsEl = $('#mcp-harness-pills');
  if ($('#mcp-ext-compte')) $('#mcp-ext-compte').textContent = String(mcpServersListe.length);
  const unconfCount = discoveredMcpListe.filter(d => !d.alreadyConfigured).length;
  const discBadge = $('#mcp-disc-compte');
  if (discBadge) {
    discBadge.hidden = unconfCount === 0;
    discBadge.textContent = `+${unconfCount}`;
  }
  const bImportAll = $('#btn-mcp-import-all');
  if (bImportAll) bImportAll.hidden = unconfCount === 0;

  if (confEl) {
    if (!mcpServersListe.length) {
      confEl.replaceChildren(Object.assign(document.createElement('p'), { className: 'doux', textContent: t('ui.settings.mcp_empty') }));
    } else {
      confEl.replaceChildren(...mcpServersListe.map(srv => {
        const card = Object.assign(document.createElement('div'), {
          className: 'mcp-srv-card' + (!srv.enabled ? ' disabled' : '') + (reglagesProjet && !srv.inherited ? ' est-surcharge' : '')
        });
        const top = Object.assign(document.createElement('div'), { className: 'mcp-srv-top' });
        const ident = Object.assign(document.createElement('div'), { className: 'mcp-srv-ident' });
        ident.append(
          Object.assign(document.createElement('strong'), { textContent: srv.name }),
          Object.assign(document.createElement('span'), { className: 'badge-mode', textContent: srv.transport || 'stdio' })
        );
        if (reglagesProjet) {
          const origKey = srv.inherited ? 'ui.settings.task_inherited' : (srv.overridden ? 'ui.settings.task_overridden' : 'ui.settings.task_project');
          ident.append(Object.assign(document.createElement('span'), {
            className: srv.inherited ? 'badge-herite' : 'badge-surcharge',
            textContent: t(origKey)
          }));
        }
        if (Array.isArray(srv.envKeys) && srv.envKeys.length) {
          ident.append(Object.assign(document.createElement('span'), {
            className: 'badge-herite',
            textContent: t('ui.settings.mcp_env_keys', { keys: srv.envKeys.join(', ') })
          }));
        }

        const acts = Object.assign(document.createElement('div'), { className: 'mcp-srv-acts' });
        const lblEn = Object.assign(document.createElement('label'), { className: 'perm-auto-lbl' });
        const cbEn = Object.assign(document.createElement('input'), { type: 'checkbox', checked: !!srv.enabled });
        cbEn.addEventListener('change', async () => {
          const payload = { nom: 'basculer-mcp', name: srv.name, enabled: cbEn.checked };
          if (reglagesProjet) payload.project = reglagesProjet;
          const r = await api('action', payload).catch(e => ({ ok: false, message: e.message }));
          toast(r.message, !r.ok);
          if (r.ok) { await chargerConfig(); sonder(); }
        });
        lblEn.append(cbEn, Object.assign(document.createElement('span'), { textContent: t('ui.settings.mcp_enabled') }));

        const selPol = document.createElement('select');
        for (const [val, key] of [['ask', 'ui.settings.mcp_policy_ask'], ['auto', 'ui.settings.mcp_policy_auto'], ['deny', 'ui.settings.mcp_policy_deny']]) {
          selPol.add(new Option(t(key), val, false, srv.policy === val));
        }
        selPol.addEventListener('change', async () => {
          const payload = { nom: 'basculer-mcp', name: srv.name, policy: selPol.value };
          if (reglagesProjet) payload.project = reglagesProjet;
          const r = await api('action', payload).catch(e => ({ ok: false, message: e.message }));
          toast(r.message, !r.ok);
          if (r.ok) { await chargerConfig(); sonder(); }
        });

        const outPre = Object.assign(document.createElement('pre'), { className: 'mcp-test-out', hidden: true });
        const bTest = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.settings.mcp_test') });
        bTest.addEventListener('click', () => avecChargement(bTest, async () => {
          const payload = { nom: 'tester-mcp', name: srv.name };
          if (reglagesProjet) payload.project = reglagesProjet;
          const r = await api('action', payload).catch(e => ({ ok: false, error: e.message }));
          outPre.textContent = formaterTestMcp(r);
          outPre.hidden = false;
          toast(r.ok ? `${srv.name}: ${t('ui.settings.tools_count', { count: r.count })}` : `${srv.name}: ${r.error || 'ERR'}`, !r.ok);
        }));

        const rulesBox = Object.assign(document.createElement('div'), { className: 'mcp-srv-rules', hidden: true });
        const bRules = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.settings.mcp_rules_btn') });
        bRules.addEventListener('click', () => { rulesBox.hidden = !rulesBox.hidden; });

        acts.append(lblEn, selPol, bTest, bRules);

        if (!reglagesProjet || !srv.inherited) {
          const isRevert = !!reglagesProjet && !!srv.overridden;
          const bDel = Object.assign(document.createElement('button'), {
            type: 'button',
            className: isRevert ? 'mini-btn' : 'mini-btn mini-ico btn-suppr-ico',
            textContent: isRevert ? t('ui.settings.mcp_revert') : '✕',
            title: isRevert ? t('ui.settings.mcp_revert') : t('ui.settings.mcp_remove'),
            'aria-label': isRevert ? t('ui.settings.mcp_revert') : t('ui.settings.mcp_remove')
          });
          bDel.addEventListener('click', () => {
            const msgKey = isRevert ? 'ui.settings.mcp_revert_confirm' : 'ui.settings.mcp_remove_confirm';
            confirmerAction(t(msgKey, { name: srv.name }), () => avecChargement(bDel, async () => {
              const payload = { nom: 'supprimer-mcp', name: srv.name };
              if (reglagesProjet) payload.project = reglagesProjet;
              const r = await api('action', payload).catch(e => ({ ok: false, message: e.message }));
              toast(r.message, !r.ok);
              if (r.ok) { await chargerConfig(); sonder(); }
            }));
          });
          acts.append(bDel);
        }

        top.append(ident, acts);
        const cmdTxt = srv.transport === 'http'
          ? srv.url
          : [srv.command, ...(srv.args || [])].filter(Boolean).join(' ');
        const cmdEl = Object.assign(document.createElement('code'), { className: 'mcp-srv-cmd', textContent: cmdTxt });

        const grid = Object.assign(document.createElement('div'), { className: 'mcp-srv-rules-grid' });
        const mkRuleInput = (lblKey, val, type = 'text') => {
          const lb = document.createElement('label');
          lb.append(document.createTextNode(t(lblKey)));
          const inp = Object.assign(document.createElement('input'), { type, value: val });
          lb.append(inp);
          grid.append(lb);
          return inp;
        };
        const inAllow = mkRuleInput('ui.settings.mcp_allow_tools', (srv.allowTools || []).join(', '));
        const inDeny = mkRuleInput('ui.settings.mcp_deny_tools', (srv.denyTools || []).join(', '));
        const inAuto = mkRuleInput('ui.settings.mcp_auto_tools', (srv.autoTools || []).join(', '));
        const inTimeout = mkRuleInput('ui.settings.mcp_timeout', String(srv.timeoutMs || 10000), 'number');
        const foot = Object.assign(document.createElement('div'), { className: 'mcp-form-foot' });
        const bSaveR = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn principal', textContent: t('ui.settings.mcp_save_rules') });
        bSaveR.addEventListener('click', () => avecChargement(bSaveR, async () => {
          const payload = {
            nom: 'basculer-mcp',
            name: srv.name,
            allowTools: inAllow.value,
            denyTools: inDeny.value,
            autoTools: inAuto.value,
            timeoutMs: Number(inTimeout.value) || 10000
          };
          if (reglagesProjet) payload.project = reglagesProjet;
          const r = await api('action', payload).catch(e => ({ ok: false, message: e.message }));
          toast(r.message, !r.ok);
          if (r.ok) { await chargerConfig(); sonder(); }
        }));
        foot.append(bSaveR);
        rulesBox.append(grid, foot);

        card.append(top, cmdEl, rulesBox, outPre);
        return card;
      }));
    }
  }

  const presetsEl = $('#liste-mcp-presets');
  const envBadge = $('#mcp-cua-env');
  if (envBadge && computerUseEnvInfo) {
    envBadge.hidden = false;
    if (computerUseEnvInfo.interactiveDesktop) {
      const ocrLabel = computerUseEnvInfo.ocrEngine || t('ui.settings.mcp_cua_ocr_none');
      envBadge.textContent = t('ui.settings.mcp_cua_env_ok', { ocr: ocrLabel });
      envBadge.className = 'badge-mode';
    } else {
      envBadge.textContent = t('ui.settings.mcp_cua_env_headless');
      envBadge.className = 'badge-mode badge-surcharge';
    }
  }
  if (presetsEl) {
    presetsEl.replaceChildren(...computerUsePresetsListe.map(p => {
      const card = Object.assign(document.createElement('div'), { className: 'mcp-srv-card' });
      const top = Object.assign(document.createElement('div'), { className: 'mcp-srv-top' });
      const ident = Object.assign(document.createElement('div'), { className: 'mcp-srv-ident' });
      const catKey = p.category === 'desktop' ? 'ui.settings.mcp_preset_cat_desktop' : 'ui.settings.mcp_preset_cat_browser';
      const mouseKey = p.mouseMode === 'isolated_session'
        ? 'ui.settings.mcp_preset_mouse_isolated'
        : p.mouseMode === 'browser_cdp'
          ? 'ui.settings.mcp_preset_mouse_cdp'
          : p.mouseMode === 'physical'
            ? 'ui.settings.mcp_preset_mouse_physical'
            : 'ui.settings.mcp_preset_mouse_virtual';
      const mouseCls = p.mouseMode === 'physical' ? 'badge-surcharge' : 'badge-herite';
      ident.append(
        Object.assign(document.createElement('strong'), { textContent: p.id }),
        Object.assign(document.createElement('span'), { className: 'badge-mode', textContent: t(catKey) }),
        Object.assign(document.createElement('span'), { className: mouseCls, textContent: t(mouseKey) }),
        Object.assign(document.createElement('span'), {
          className: p.available ? 'badge-herite' : 'badge-surcharge',
          textContent: p.available ? t('ui.settings.mcp_preset_ready') : t('ui.settings.mcp_preset_missing', { bin: p.requires || '' }),
          title: p.installHint || ''
        })
      );
      const acts = Object.assign(document.createElement('div'), { className: 'mcp-srv-acts' });
      if (p.alreadyConfigured) {
        acts.append(Object.assign(document.createElement('span'), { className: 'badge-mode badge-proj-ov', textContent: t('ui.settings.mcp_imported_badge') }));
      } else {
        const bAdd = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'mini-btn principal',
          textContent: t('ui.settings.mcp_preset_add'),
          title: p.installHint || ''
        });
        bAdd.addEventListener('click', () => avecChargement(bAdd, async () => {
          const payload = { nom: 'installer-preset-mcp', id: p.id, policy: 'ask' };
          if (reglagesProjet) payload.project = reglagesProjet;
          const r = await api('action', payload).catch(e => ({ ok: false, message: e.message }));
          toast(r.message, !r.ok);
          if (r.ok) { await chargerConfig(); sonder(); }
        }));
        acts.append(bAdd);
      }
      top.append(ident, acts);
      const descEl = Object.assign(document.createElement('p'), { className: 'doux', textContent: t(p.descKey) });
      const cmdTxt = [p.command, ...(p.args || [])].filter(Boolean).join(' ');
      const cmdEl = Object.assign(document.createElement('code'), { className: 'mcp-srv-cmd', textContent: cmdTxt });
      card.append(top, descEl, cmdEl);
      return card;
    }));
  }

  if (pillsEl) {
    const harnesses = [...new Set(discoveredMcpListe.map(d => d.harness).filter(Boolean))];
    if (mcpHarnessFiltre && !harnesses.includes(mcpHarnessFiltre)) mcpHarnessFiltre = '';
    pillsEl.hidden = harnesses.length <= 1;
    if (harnesses.length > 1) {
      const mkPill = (label, val) => {
        const b = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'mini-btn mcp-harness-pill',
          textContent: label
        });
        b.setAttribute('aria-pressed', String(mcpHarnessFiltre === val));
        b.addEventListener('click', () => { mcpHarnessFiltre = val; afficherServeursMcp(); });
        return b;
      };
      pillsEl.replaceChildren(
        mkPill(`${t('ui.settings.mcp_filter_all')} (${discoveredMcpListe.length})`, ''),
        ...harnesses.map(h => mkPill(`${h} (${discoveredMcpListe.filter(d => d.harness === h).length})`, h))
      );
    }
  }

  if (discEl) {
    const q = ($('#filtre-mcp-decouverts')?.value || '').trim().toLowerCase();
    const filtered = discoveredMcpListe.filter(d => {
      if (mcpHarnessFiltre && d.harness !== mcpHarnessFiltre) return false;
      if (!q) return true;
      return `${d.name} ${d.harness} ${d.command || ''} ${d.url || ''}`.toLowerCase().includes(q);
    });
    if (!filtered.length) {
      discEl.replaceChildren(Object.assign(document.createElement('p'), { className: 'doux', textContent: t('ui.settings.mcp_discovered_empty') }));
    } else {
      discEl.replaceChildren(...filtered.map(d => {
        const card = Object.assign(document.createElement('div'), { className: 'mcp-srv-card' });
        const top = Object.assign(document.createElement('div'), { className: 'mcp-srv-top' });
        const ident = Object.assign(document.createElement('div'), { className: 'mcp-srv-ident' });
        ident.append(
          Object.assign(document.createElement('strong'), { textContent: d.name }),
          Object.assign(document.createElement('span'), { className: 'badge-mode', textContent: d.harness, title: d.sourcePath || '' }),
          Object.assign(document.createElement('span'), { className: 'badge-herite', textContent: d.transport || 'stdio' })
        );
        if (d.projectMatch) {
          ident.append(Object.assign(document.createElement('span'), { className: 'badge-surcharge', textContent: t('ui.settings.mcp_project_match') }));
        }
        const acts = Object.assign(document.createElement('div'), { className: 'mcp-srv-acts' });
        const outPre = Object.assign(document.createElement('pre'), { className: 'mcp-test-out', hidden: true });
        const bTest = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.settings.mcp_test') });
        bTest.addEventListener('click', () => avecChargement(bTest, async () => {
          const payload = { nom: 'tester-mcp', name: d.name };
          if (reglagesProjet) payload.project = reglagesProjet;
          const r = await api('action', payload).catch(e => ({ ok: false, error: e.message }));
          outPre.textContent = formaterTestMcp(r);
          outPre.hidden = false;
          toast(r.ok ? `${d.name}: ${t('ui.settings.tools_count', { count: r.count })}` : `${d.name}: ${r.error || 'ERR'}`, !r.ok);
        }));
        acts.append(bTest);
        if (d.alreadyConfigured) {
          acts.append(Object.assign(document.createElement('span'), { className: 'badge-mode badge-proj-ov', textContent: t('ui.settings.mcp_imported_badge') }));
        } else {
          const bImp = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn principal', textContent: t('ui.settings.mcp_import_btn') });
          bImp.addEventListener('click', () => avecChargement(bImp, async () => {
            const payload = { nom: 'importer-mcp', name: d.name, policy: 'ask' };
            if (reglagesProjet) payload.project = reglagesProjet;
            const r = await api('action', payload).catch(e => ({ ok: false, message: e.message }));
            toast(r.message, !r.ok);
            if (r.ok) { await chargerConfig(); sonder(); }
          }));
          acts.append(bImp);
        }
        top.append(ident, acts);
        const cmdTxt = d.transport === 'http'
          ? d.url
          : [d.command, ...(d.args || [])].filter(Boolean).join(' ');
        card.append(top, Object.assign(document.createElement('code'), { className: 'mcp-srv-cmd', textContent: cmdTxt }), outPre);
        return card;
      }));
    }
  }
}

let updProgressTimer = null;
let updJustUpdatedDismissed = false;
let updRestartReconnecting = false;

function formatBytesHuman(bytes) {
  const n = Number(bytes || 0);
  if (!n || n < 0) return '-';
  if (n < 1024) return `${n} ${t('ui.unit.b')}`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} ${t('ui.unit.kb')}`;
  return `${(n / (1024 * 1024)).toFixed(1)} ${t('ui.unit.mb')}`;
}

function fermerMenuUpdateTopbar() {
  const pop = $('#topbar-upd-pop');
  const btn = $('#brand-version');
  if (pop) pop.hidden = true;
  if (btn) btn.setAttribute('aria-expanded', 'false');
}

function basculerMenuUpdateTopbar(ev) {
  if (ev) ev.stopPropagation();
  const pop = $('#topbar-upd-pop');
  const btn = $('#brand-version');
  if (!pop || !btn) {
    ouvrirSectionMisesAJour();
    return;
  }
  const willOpen = pop.hidden;
  if (typeof fermerMenuInstances === 'function') fermerMenuInstances();
  pop.hidden = !willOpen;
  btn.setAttribute('aria-expanded', String(willOpen));
  if (willOpen && dernierUpdate) {
    majAffichageUpdate(dernierUpdate);
  }
}

function ouvrirSectionMisesAJour() {
  fermerMenuUpdateTopbar();
  ouvrirOnglet('reglages');
  if (typeof selectSettingsCategory === 'function') {
    selectSettingsCategory('diagnostics', { clearSearch: true, scrollTop: false });
  }
  const card = $('#carte-mises-a-jour');
  if (card) {
    card.open = true;
    requestAnimationFrame(() => scrollDansConteneur(card, $('[data-panneau="reglages"]'), 'start', ANIME));
  }
}

function majProgressionUpdate(prog) {
  const box = $('#upd-progress');
  const popProg = $('#topbar-upd-prog');
  if (!prog) return;
  const active = !!prog.active;
  const phase = prog.phase || 'idle';
  updInstalling = active || phase === 'restarting';
  majGlobalProgress();
  if (!active && phase === 'idle') {
    if (box) box.hidden = true;
    if (popProg) popProg.hidden = true;
    return;
  }
  if (box) box.hidden = false;
  if (popProg) popProg.hidden = false;
  const stepIdx = Number(prog.step || 0);
  const isErr = phase === 'error';
  const isDone = phase === 'done';
  if (box) {
    for (const el of box.querySelectorAll('[data-upd-step]')) {
      const idx = Number(el.dataset.updStep);
      el.classList.remove('done', 'active', 'err');
      if (isDone) el.classList.add('done');
      else if (isErr) {
        if (idx < stepIdx) el.classList.add('done');
        else if (idx === stepIdx) el.classList.add('err');
      } else if (idx < stepIdx) {
        el.classList.add('done');
      } else if (idx === stepIdx) {
        el.classList.add('active');
      }
    }
  }
  const pct = Math.max(0, Math.min(100, Number(prog.percent || 0)));
  if ($('#upd-bar-fill')) $('#upd-bar-fill').style.width = `${pct}%`;
  if ($('#topbar-upd-bar-fill')) $('#topbar-upd-bar-fill').style.width = `${pct}%`;
  if ($('#upd-bar-pct')) {
    $('#upd-bar-pct').textContent = prog.bytesTotal > 0 && phase === 'downloading'
      ? `${pct}% · ${formatBytesHuman(prog.bytesDownloaded)}/${formatBytesHuman(prog.bytesTotal)}`
      : `${pct}%`;
  }
  let detailTxt = prog.error || prog.detail || '';
  if (phase === 'downloading' && prog.speedBps > 0) {
    detailTxt = `${detailTxt} (${formatBytesHuman(prog.speedBps)}/s)`;
  }
  if (phase === 'restarting') {
    detailTxt = t('ui.upd.restarting', { ver: prog.targetVersion || '' });
  }
  const detEl = $('#upd-progress-detail');
  if (detEl) {
    detEl.textContent = detailTxt;
    detEl.classList.toggle('err', isErr);
  }
  const popTxt = $('#topbar-upd-prog-txt');
  if (popTxt) {
    popTxt.textContent = detailTxt ? `${pct}% · ${detailTxt}` : `${pct}%`;
    popTxt.classList.toggle('err', isErr);
  }
  if (phase === 'restarting' && !updRestartReconnecting) {
    updRestartReconnecting = true;
    attendreReconnexionApresUpdate(prog.targetVersion || '');
  }
}

function attendreReconnexionApresUpdate(targetVer) {
  if ($('#connexion')) {
    $('#connexion').textContent = t('ui.upd.restarting', { ver: targetVer || '?' });
    $('#connexion').hidden = false;
  }
  let tries = 0;
  const poll = setInterval(async () => {
    tries++;
    if (tries > 60) {
      clearInterval(poll);
      updRestartReconnecting = false;
      const cx = $('#connexion');
      if (cx) {
        cx.replaceChildren();
        const msgSpan = document.createElement('span');
        msgSpan.textContent = t('ui.upd.restarting', { ver: targetVer || '?' }) + ' ';
        const reloadBtn = document.createElement('button');
        reloadBtn.type = 'button';
        reloadBtn.className = 'mini-btn principal';
        reloadBtn.textContent = t('ui.banner.reload');
        reloadBtn.addEventListener('click', () => location.reload());
        cx.append(msgSpan, reloadBtn);
        cx.hidden = false;
      }
      return;
    }
    try {
      const r = await api('update/status');
      if (r && r.ok && r.update && r.update.currentVersion) {
        if (r.update.currentVersion !== appVersion || (targetVer && r.update.currentVersion === targetVer)) {
          clearInterval(poll);
          location.reload();
        }
      }
    } catch {
      // Server restarting — wait for new instance
    }
  }, 900);
}

function demarrerSuiviProgressionUpdate() {
  if (updProgressTimer) clearInterval(updProgressTimer);
  updProgressTimer = setInterval(async () => {
    try {
      const r = await api('update/status');
      if (r && r.update) majAffichageUpdate(r.update);
      if (r && r.progress) {
        majProgressionUpdate(r.progress);
        const ph = r.progress.phase || 'idle';
        if (!r.progress.active && ph !== 'restarting') {
          clearInterval(updProgressTimer);
          updProgressTimer = null;
          if (ph === 'done') toast(r.progress.detail || 'OK');
          else if (ph === 'error' && r.progress.error) toast(r.progress.error, true);
        }
      }
    } catch {
      if (updRestartReconnecting) {
        clearInterval(updProgressTimer);
        updProgressTimer = null;
      }
    }
  }, 300);
}

let changelogShowTech = localStorage.getItem('changelog_tech') === '1';
const CHANGELOG_PAGE_SIZE = 8;
const changelogMetaCache = new WeakMap();

function sanitizePlainChangelogText(text) {
  return String(text || '')
    .replace(/\s*\(\s*D-0\d{3}(?:\s*[,;/]\s*D-0\d{3})*\s*\)/gi, '')
    .replace(/\b(?:decision\s+)?D-0\d{3}\b/gi, '')
    .replace(/\s{2,}/g, ' ')
    .replace(/\s+([,.;:])/g, '$1')
    .trim();
}

function compareSemverStr(a, b) {
  const parse = v => String(v || '').replace(/^v/i, '').split('-')[0].split('.').map(n => parseInt(n, 10) || 0);
  const pa = parse(a);
  const pb = parse(b);
  for (let i = 0; i < 3; i++) {
    const da = pa[i] || 0;
    const db = pb[i] || 0;
    if (da !== db) return da > db ? 1 : -1;
  }
  return 0;
}

function getReleaseMeta(rel) {
  if (!rel || typeof rel !== 'object') {
    return { highlights: [], plainSearch: '', fullSearch: '' };
  }
  const rawNotes = String(rel.notes || '');
  const cached = changelogMetaCache.get(rel);
  if (cached && cached.rawNotes === rawNotes) return cached;

  const lines = rawNotes.replace(/\r\n/g, '\n').split('\n');
  let inTech = false;
  let inCode = false;
  const plainLines = [];
  const highlights = [];

  for (let i = 0; i < lines.length; i++) {
    const raw = lines[i];
    const trimmed = raw.trim();
    if (trimmed.startsWith('```')) { inCode = !inCode; continue; }
    if (inCode || !trimmed) continue;
    if (/^---+$/.test(trimmed) || /^#{2,4}\s+/.test(trimmed)) {
      inTech = false;
      continue;
    }
    if (/^\*\*(?:Plain(?:\s+words)?|Humanis[e\u00e9])\*\*\s*:?$/i.test(trimmed)) {
      inTech = false;
      continue;
    }
    if (/^\*\*(?:Technical(?:\s+details)?|Technique)\*\*\s*:?$/i.test(trimmed)) {
      inTech = true;
      continue;
    }
    if (inTech) continue;

    const cleanLine = sanitizePlainChangelogText(trimmed);
    if (!cleanLine) continue;
    plainLines.push(cleanLine);

    if (highlights.length < 3) {
      const bullet = raw.match(/^\s*[-*]\s+(.+)$/);
      if (bullet) {
        const cleanBullet = sanitizePlainChangelogText(bullet[1]);
        const boldMatch = cleanBullet.match(/^\*\*([^*]+)\*\*/);
        let item = boldMatch ? boldMatch[1].replace(/[:.]\s*$/, '').trim() : cleanBullet.replace(/`([^`]+)`/g, '$1');
        if (!boldMatch && item.length > 96) {
          const cut = item.search(/[.:;]\s/);
          item = (cut > 20 && cut <= 96) ? item.slice(0, cut) : (item.slice(0, 93).trimEnd() + '…');
        }
        if (item && !highlights.includes(item)) highlights.push(item);
      }
    }
  }

  const headerPrefix = `${rel.version || ''} ${rel.tag || ''} ${rel.publishedAt || ''}`;
  const meta = {
    rawNotes,
    highlights,
    plainSearch: `${headerPrefix} ${plainLines.join(' ')}`.toLowerCase(),
    fullSearch: `${headerPrefix} ${rawNotes}`.toLowerCase(),
  };
  changelogMetaCache.set(rel, meta);
  return meta;
}

function appendInlineMarkdown(parent, text) {
  const src = String(text || '');
  const re = /(`[^`]+`|\*\*[^*]+\*\*|\*[^*\n]+\*|\[[^\]]+\]\((https?:\/\/[^\s)]+)\))/g;
  let last = 0;
  let m;
  while ((m = re.exec(src)) !== null) {
    if (m.index > last) parent.appendChild(document.createTextNode(src.slice(last, m.index)));
    const tok = m[0];
    if (tok.startsWith('`') && tok.endsWith('`')) {
      const code = document.createElement('code');
      code.className = 'cl-code';
      code.textContent = tok.slice(1, -1);
      parent.appendChild(code);
    } else if (tok.startsWith('**') && tok.endsWith('**')) {
      const strong = document.createElement('strong');
      appendInlineMarkdown(strong, tok.slice(2, -2));
      parent.appendChild(strong);
    } else if (tok.startsWith('*') && tok.endsWith('*')) {
      const em = document.createElement('em');
      appendInlineMarkdown(em, tok.slice(1, -1));
      parent.appendChild(em);
    } else if (tok.startsWith('[') && m[2]) {
      const label = tok.slice(1, tok.indexOf(']('));
      const a = document.createElement('a');
      a.className = 'cl-link';
      a.href = m[2];
      a.target = '_blank';
      a.rel = 'noopener';
      a.textContent = label || m[2];
      parent.appendChild(a);
    } else {
      parent.appendChild(document.createTextNode(tok));
    }
    last = re.lastIndex;
  }
  if (last < src.length) parent.appendChild(document.createTextNode(src.slice(last)));
}

function classifyChangelogSection(title) {
  const low = String(title || '').toLowerCase();
  if (/add|new|feature|ajout|nouveau/.test(low)) return { cls: 'kind-added', icon: '+' };
  if (/fix|bug|patch|repair|corrig|correctif/.test(low)) return { cls: 'kind-fixed', icon: '*' };
  if (/secur|break|remov|deprecat|danger|supprim/.test(low)) return { cls: 'kind-security', icon: '!' };
  if (/chang|improv|updat|enhanc|perf|modif|amelior/.test(low)) return { cls: 'kind-changed', icon: '~' };
  return { cls: '', icon: '#' };
}

function rendreMarkdownChangelog(mdText) {
  const root = document.createDocumentFragment();
  const lines = String(mdText || '').replace(/\r\n/g, '\n').split('\n');
  let container = root;
  let curBlockKind = 'root';
  let currentUl = null;
  let lastLi = null;
  let nestedUl = null;
  let inCode = false;
  let codeBuf = [];

  const resetLists = () => { currentUl = null; lastLi = null; nestedUl = null; };
  const closeSubblock = () => { resetLists(); container = root; curBlockKind = 'root'; };

  const openSubblock = (kind) => {
    resetLists();
    curBlockKind = kind;
    const box = document.createElement('div');
    box.className = 'cl-subblock ' + (kind === 'tech' ? 'cl-subblock-tech' : 'cl-subblock-plain');
    const lbl = document.createElement('div');
    lbl.className = 'cl-subblock-label';
    lbl.textContent = kind === 'tech' ? t('ui.upd.tech_badge') : t('ui.upd.plain_badge');
    box.appendChild(lbl);
    root.appendChild(box);
    container = box;
  };

  for (let i = 0; i < lines.length; i++) {
    const raw = lines[i];
    const trimmed = raw.trim();

    if (trimmed.startsWith('```')) {
      if (inCode) {
        const pre = document.createElement('pre');
        pre.className = 'cl-codeblock';
        pre.textContent = codeBuf.join('\n');
        container.appendChild(pre);
        codeBuf = [];
        inCode = false;
      } else {
        resetLists();
        inCode = true;
      }
      continue;
    }
    if (inCode) {
      codeBuf.push(raw);
      continue;
    }

    if (!trimmed) {
      resetLists();
      continue;
    }

    if (/^---+$/.test(trimmed)) {
      closeSubblock();
      const hr = document.createElement('hr');
      hr.className = 'cl-hr';
      root.appendChild(hr);
      continue;
    }

    const h2 = trimmed.match(/^##\s+(.+)$/);
    if (h2) {
      closeSubblock();
      const el = document.createElement('div');
      el.className = 'cl-h2';
      appendInlineMarkdown(el, h2[1]);
      root.appendChild(el);
      continue;
    }

    const h3 = trimmed.match(/^#{3,4}\s+(.+)$/);
    if (h3) {
      closeSubblock();
      const title = h3[1].trim();
      const info = classifyChangelogSection(title);
      const badge = document.createElement('div');
      badge.className = 'cl-sec-head' + (info.cls ? ' ' + info.cls : '');
      badge.textContent = info.icon + ' ' + title;
      root.appendChild(badge);
      continue;
    }

    if (/^\*\*(?:Plain(?:\s+words)?|Humanis[e\u00e9])\*\*\s*:?$/i.test(trimmed)) {
      openSubblock('plain');
      continue;
    }
    if (/^\*\*(?:Technical(?:\s+details)?|Technique)\*\*\s*:?$/i.test(trimmed)) {
      openSubblock('tech');
      continue;
    }

    const bullet = raw.match(/^(\s*)[-*]\s+(.+)$/);
    if (bullet) {
      const indent = bullet[1].length;
      const itemTxt = curBlockKind === 'tech' ? bullet[2] : sanitizePlainChangelogText(bullet[2]);
      if (indent >= 2 && lastLi) {
        if (!nestedUl) {
          nestedUl = document.createElement('ul');
          nestedUl.className = 'cl-list cl-list-nested';
          lastLi.appendChild(nestedUl);
        }
        const subLi = document.createElement('li');
        appendInlineMarkdown(subLi, itemTxt);
        nestedUl.appendChild(subLi);
      } else {
        nestedUl = null;
        if (!currentUl) {
          currentUl = document.createElement('ul');
          currentUl.className = 'cl-list';
          container.appendChild(currentUl);
        }
        const li = document.createElement('li');
        appendInlineMarkdown(li, itemTxt);
        currentUl.appendChild(li);
        lastLi = li;
      }
      continue;
    }

    resetLists();
    const p = document.createElement('p');
    p.className = 'cl-p';
    appendInlineMarkdown(p, curBlockKind === 'tech' ? trimmed : sanitizePlainChangelogText(trimmed));
    container.appendChild(p);
  }

  if (inCode && codeBuf.length) {
    const pre = document.createElement('pre');
    pre.className = 'cl-codeblock';
    pre.textContent = codeBuf.join('\n');
    container.appendChild(pre);
  }
  return root;
}

function construireReleasesListe(upd) {
  if (!upd) return [];
  if (Array.isArray(upd.releases) && upd.releases.length > 0) {
    return upd.releases;
  }
  if (upd.releaseNotes) {
    return [{
      version: upd.latestVersion || upd.currentVersion || '',
      tag: upd.latestVersion ? ('v' + upd.latestVersion) : '',
      publishedAt: upd.publishedAt || '',
      prerelease: !!upd.isPrerelease,
      url: upd.releaseUrl || '',
      notes: upd.releaseNotes,
    }];
  }
  return [];
}

function rendreReleaseCarte(rel, idx, curVer, latestVer) {
  const card = document.createElement('article');
  card.className = 'cl-release';
  const ver = String(rel.version || '').replace(/^v/i, '');
  if (ver) card.dataset.ver = ver;
  const isLatest = (idx === 0) || (latestVer && ver === latestVer);
  const isCurrent = !!(curVer && ver === curVer);
  if (isLatest) card.classList.add('is-latest');

  const head = document.createElement('div');
  head.className = 'cl-release-head';
  const meta = document.createElement('div');
  meta.className = 'cl-release-meta';

  const verEl = document.createElement('span');
  verEl.className = 'cl-ver';
  verEl.textContent = ver ? ('v' + ver) : (rel.tag || 'Release');
  meta.appendChild(verEl);

  if (rel.publishedAt) {
    const dt = document.createElement('span');
    dt.className = 'cl-date';
    dt.textContent = String(rel.publishedAt).slice(0, 10);
    meta.appendChild(dt);
  }
  if (isLatest) {
    const tagL = document.createElement('span');
    tagL.className = 'cl-tag cl-tag-latest';
    tagL.textContent = t('ui.upd.tag_latest');
    meta.appendChild(tagL);
  }
  if (isCurrent) {
    const tagC = document.createElement('span');
    tagC.className = 'cl-tag cl-tag-current';
    tagC.textContent = t('ui.upd.tag_current');
    meta.appendChild(tagC);
  }
  if (rel.prerelease) {
    const tagP = document.createElement('span');
    tagP.className = 'cl-tag cl-tag-pre';
    tagP.textContent = t('ui.upd.tag_prerelease');
    meta.appendChild(tagP);
  }
  head.appendChild(meta);

  if (rel.url && /^https?:\/\//i.test(rel.url)) {
    const a = document.createElement('a');
    a.className = 'cl-gh-link';
    a.href = rel.url;
    a.target = '_blank';
    a.rel = 'noopener';
    a.textContent = t('ui.upd.open_github');
    head.appendChild(a);
  }
  card.appendChild(head);

  const metaInfo = getReleaseMeta(rel);
  if (metaInfo.highlights.length > 0) {
    const sumEl = document.createElement('div');
    sumEl.className = 'cl-summary';
    const sumLbl = document.createElement('span');
    sumLbl.className = 'cl-summary-label';
    sumLbl.textContent = t('ui.upd.summary_badge');
    const sumTxt = document.createElement('span');
    sumTxt.className = 'cl-summary-text';
    sumTxt.textContent = metaInfo.highlights.join(' · ');
    sumEl.append(sumLbl, sumTxt);
    card.appendChild(sumEl);
  }

  const body = document.createElement('div');
  body.className = 'cl-release-content';
  if (rel.notes && rel.notes.trim()) {
    body.appendChild(rendreMarkdownChangelog(rel.notes));
  } else {
    const emp = document.createElement('p');
    emp.className = 'cl-p doux';
    emp.textContent = t('ui.upd.no_notes');
    body.appendChild(emp);
  }
  card.appendChild(body);
  return card;
}

function construireResumeConsolide(releases, curVer, latestVer) {
  if (!curVer || !Array.isArray(releases) || releases.length < 2) return null;
  const newer = releases.filter(r => r && r.version && compareSemverStr(r.version, curVer) > 0);
  if (newer.length < 2) return null;

  const items = [];
  const maxItems = 6;
  const perRel = newer.length <= 3 ? 2 : 1;
  for (const rel of newer) {
    const meta = getReleaseMeta(rel);
    const ver = String(rel.version || '').replace(/^v/i, '');
    for (const hl of meta.highlights.slice(0, perRel)) {
      items.push({ ver, text: hl });
      if (items.length >= maxItems) break;
    }
    if (items.length >= maxItems) break;
  }
  if (items.length === 0) return null;

  const box = document.createElement('section');
  box.className = 'cl-consolidated-summary';
  const hdr = document.createElement('div');
  hdr.className = 'cl-consolidated-head';
  const badge = document.createElement('span');
  badge.className = 'cl-summary-label';
  badge.textContent = t('ui.upd.summary_badge');
  const title = document.createElement('span');
  title.className = 'cl-consolidated-title';
  const toVer = String(latestVer || newer[0].version || '').replace(/^v/i, '');
  title.textContent = t('ui.upd.consolidated_title', { count: newer.length, from: curVer, to: toVer });
  hdr.append(badge, title);
  box.appendChild(hdr);

  const ul = document.createElement('ul');
  ul.className = 'cl-consolidated-list';
  for (const it of items) {
    const li = document.createElement('li');
    const vTag = document.createElement('span');
    vTag.className = 'cl-consolidated-ver';
    vTag.textContent = 'v' + it.ver;
    const txt = document.createElement('span');
    txt.textContent = it.text;
    li.append(vTag, txt);
    ul.appendChild(li);
  }
  box.appendChild(ul);
  return box;
}

function signatureNotesUpdate(upd, query, limit, pageSize, techFilterMode) {
  const rels = construireReleasesListe(upd);
  const first = rels[0] || {};
  const last = rels[rels.length - 1] || {};
  const notesLen = rels.reduce((sum, r) => sum + String(r.notes || '').length, 0);
  return [
    (upd && upd.currentVersion) || appVersion || '',
    (upd && upd.latestVersion) || '',
    rels.length,
    first.version || first.tag || '',
    last.version || last.tag || '',
    notesLen,
    String(query || '').trim().toLowerCase(),
    Number(limit || 0),
    Number(pageSize || 0),
    techFilterMode || 'all',
    langue || '',
  ].join('|');
}

function appendMoreChangelogReleases(targetEl, count) {
  const st = targetEl && targetEl._clState;
  if (!st || st.renderedCount >= st.filtered.length) return 0;
  const step = Math.max(1, Number(count || st.pageSize || CHANGELOG_PAGE_SIZE));
  const end = Math.min(st.filtered.length, st.renderedCount + step);
  const frag = document.createDocumentFragment();
  for (let i = st.renderedCount; i < end; i++) {
    frag.appendChild(rendreReleaseCarte(st.filtered[i], i, st.curVer, st.latestVer));
  }
  const added = end - st.renderedCount;
  st.renderedCount = end;
  if (st.loadMoreBar && st.loadMoreBar.parentNode === targetEl) {
    targetEl.insertBefore(frag, st.loadMoreBar);
    const remaining = st.filtered.length - st.renderedCount;
    if (remaining <= 0) {
      st.loadMoreBar.remove();
      st.loadMoreBar = null;
    } else {
      const cntEl = st.loadMoreBar.querySelector('.cl-load-more-count');
      const btnEl = st.loadMoreBar.querySelector('.cl-load-more-btn');
      if (cntEl) cntEl.textContent = t('ui.upd.showing_count', { shown: st.renderedCount, total: st.filtered.length });
      if (btnEl) btnEl.textContent = t('ui.upd.show_more', { count: Math.min(st.pageSize || CHANGELOG_PAGE_SIZE, remaining) });
    }
  } else {
    targetEl.appendChild(frag);
  }
  return added;
}

function rendreNotesDansConteneur(targetEl, upd, opts = {}) {
  if (!targetEl) return { filtered: [], rebuilt: false };
  targetEl.classList.toggle('cl-hide-tech', !changelogShowTech);
  const releases = construireReleasesListe(upd);
  const curVer = (upd && upd.currentVersion) || appVersion || '';
  const latestVer = (upd && upd.latestVersion) || '';
  const q = String(opts.query || '').trim().toLowerCase();
  const limit = Number(opts.limit || 0);
  const pageSize = Number(opts.pageSize || 0);
  const techFilterMode = q ? (changelogShowTech ? 'tech' : 'plain') : 'all';

  let filtered = releases;
  if (q) {
    filtered = releases.filter(r => {
      const meta = getReleaseMeta(r);
      const hay = changelogShowTech ? meta.fullSearch : meta.plainSearch;
      return hay.includes(q);
    });
  }
  if (limit > 0 && filtered.length > limit) {
    filtered = filtered.slice(0, limit);
  }

  const sig = signatureNotesUpdate(upd, q, limit, pageSize, techFilterMode);
  if (!opts.force && targetEl.dataset.clSig === sig) {
    return { filtered, rebuilt: false };
  }
  targetEl.dataset.clSig = sig;
  const frag = document.createDocumentFragment();
  if (!q) {
    const consolidated = construireResumeConsolide(releases, curVer, latestVer);
    if (consolidated) frag.appendChild(consolidated);
  }
  let renderedCount = 0;
  let loadMoreBar = null;
  if (filtered.length === 0) {
    const empty = document.createElement('div');
    empty.className = 'cl-empty';
    empty.textContent = q ? t('ui.upd.no_matches') : t('ui.upd.no_notes');
    frag.appendChild(empty);
  } else {
    const initialCount = pageSize > 0 ? Math.min(pageSize, filtered.length) : filtered.length;
    for (let idx = 0; idx < initialCount; idx++) {
      frag.appendChild(rendreReleaseCarte(filtered[idx], idx, curVer, latestVer));
    }
    renderedCount = initialCount;
    const remaining = filtered.length - renderedCount;
    if (remaining > 0) {
      loadMoreBar = document.createElement('div');
      loadMoreBar.className = 'cl-load-more-bar';
      const cnt = document.createElement('span');
      cnt.className = 'cl-load-more-count';
      cnt.textContent = t('ui.upd.showing_count', { shown: renderedCount, total: filtered.length });
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'mini-btn cl-load-more-btn';
      btn.textContent = t('ui.upd.show_more', { count: Math.min(pageSize, remaining) });
      btn.addEventListener('click', () => appendMoreChangelogReleases(targetEl, pageSize));
      loadMoreBar.append(cnt, btn);
      frag.appendChild(loadMoreBar);
    }
  }
  targetEl._clState = { filtered, renderedCount, curVer, latestVer, pageSize, loadMoreBar };
  targetEl.replaceChildren(frag);
  return { filtered, rebuilt: true };
}

function majModalChangelog(opts = {}) {
  const modal = $('#modal-changelog');
  if (!modal || modal.hidden) return;
  const upd = dernierUpdate || {};
  const curVer = upd.currentVersion || appVersion || '';
  const avail = !!upd.updateAvailable && !!upd.latestVersion;
  const canSelf = upd.canSelfUpdate !== false;
  const staged = avail && !!upd.stagedVersion && upd.stagedVersion === upd.latestVersion;

  const badge = $('#changelog-ver-badge');
  if (badge) {
    const bTxt = avail
      ? `v${curVer || '?'} -> v${upd.latestVersion}`
      : (curVer ? ('v' + curVer) : 'v-');
    if (badge.textContent !== bTxt) badge.textContent = bTxt;
  }
  const instBtn = $('#changelog-install-btn');
  if (instBtn) {
    instBtn.hidden = !(avail && canSelf);
    const iTxt = t(staged ? 'ui.upd.install_ready' : 'ui.upd.install');
    if (instBtn.textContent !== iTxt) instBtn.textContent = iTxt;
  }
  const ghLink = $('#changelog-github-link');
  if (ghLink) {
    ghLink.hidden = !upd.releaseUrl;
    if (upd.releaseUrl && ghLink.href !== upd.releaseUrl) ghLink.href = upd.releaseUrl;
  }
  const techCb = $('#changelog-tech');
  if (techCb) techCb.checked = changelogShowTech;

  const q = ($('#changelog-search')?.value || '').trim();
  const bodyEl = $('#changelog-body');
  const { filtered: shown, rebuilt } = rendreNotesDansConteneur(bodyEl, upd, {
    query: q,
    pageSize: CHANGELOG_PAGE_SIZE,
    force: !!opts.force,
  });

  const pillsEl = $('#changelog-pills');
  if (pillsEl) {
    const pillsSig = `${shown.map(r => r.version || r.tag || '').join(',')}|${curVer}|${upd.latestVersion || ''}`;
    if (rebuilt || pillsEl.dataset.sig !== pillsSig) {
      pillsEl.dataset.sig = pillsSig;
      if (shown.length > 1) {
        pillsEl.hidden = false;
        const fragP = document.createDocumentFragment();
        shown.forEach((rel, idx) => {
          const ver = String(rel.version || '').replace(/^v/i, '');
          const b = document.createElement('button');
          b.type = 'button';
          b.className = 'cl-pill';
          if (idx === 0 || (upd.latestVersion && ver === upd.latestVersion)) b.classList.add('latest');
          if (curVer && ver === curVer) b.classList.add('current');
          if (rel.prerelease) b.classList.add('pre');
          b.textContent = ver ? ('v' + ver) : (rel.tag || `#${idx + 1}`);
          b.addEventListener('click', () => {
            const st = bodyEl && bodyEl._clState;
            if (st && idx >= st.renderedCount) {
              appendMoreChangelogReleases(bodyEl, idx + 1 - st.renderedCount);
            }
            const target = bodyEl?.querySelector(`.cl-release[data-ver="${CSS.escape(ver)}"]`);
            if (target) target.scrollIntoView({ behavior: 'smooth', block: 'start' });
          });
          fragP.appendChild(b);
        });
        pillsEl.replaceChildren(fragP);
      } else {
        pillsEl.hidden = true;
        pillsEl.textContent = '';
      }
    }
  }
}

function ouvrirModalChangelog() {
  const modal = $('#modal-changelog');
  if (!modal) return;
  modal.hidden = false;
  document.body.classList.add('modal-changelog-open');
  if ($('#changelog-search')) $('#changelog-search').value = '';
  majModalChangelog();
  $('#changelog-search')?.focus({ preventScroll: true });
}

function fermerModalChangelog() {
  const modal = $('#modal-changelog');
  if (modal) modal.hidden = true;
  document.body.classList.remove('modal-changelog-open');
}

function basculerPleinEcranChangelog() {
  const card = $('#modal-changelog-card');
  const btn = $('#changelog-fullscreen');
  if (!card) return;
  const full = card.classList.toggle('fullscreen');
  if (btn) {
    btn.title = t(full ? 'ui.upd.exit_fullscreen' : 'ui.upd.fullscreen');
    btn.textContent = full ? '⤡' : '⤢';
  }
}

function majAffichageUpdate(upd) {
  if (!upd) return;
  dernierUpdate = upd;
  const curVer = upd.currentVersion || appVersion || '';
  const avail = !!upd.updateAvailable && !!upd.latestVersion;
  const staged = avail && !!upd.stagedVersion && upd.stagedVersion === upd.latestVersion;
  const canSelf = upd.canSelfUpdate !== false;
  if (curVer) {
    appVersion = curVer;
    const bv = $('#brand-version');
    if (bv) {
      bv.textContent = avail ? `v${curVer} ↑` : 'v' + curVer;
      bv.title = avail
        ? t('ui.upd.banner', { latest: upd.latestVersion, current: curVer })
        : t('ui.upd.open_updates');
      bv.classList.toggle('has-update', avail);
      bv.hidden = false;
    }
  }
  if ($('#topbar-upd-ver')) {
    $('#topbar-upd-ver').textContent = avail ? `v${curVer || '?'} → v${upd.latestVersion}` : (curVer ? 'v' + curVer : '');
  }
  if ($('#topbar-upd-status')) {
    $('#topbar-upd-status').textContent = upd.error ? upd.error
      : staged ? t('ui.upd.staged_ready', { ver: upd.stagedVersion })
      : avail ? t('ui.upd.available', { latest: upd.latestVersion })
      : t('ui.upd.up_to_date', { ver: curVer || '?' });
  }
  if ($('#topbar-upd-warn')) {
    const showWarnPop = avail && !canSelf && !!upd.selfUpdateReason;
    $('#topbar-upd-warn').hidden = !showWarnPop;
    if (showWarnPop) $('#topbar-upd-warn').textContent = t('ui.upd.cannot_self_update', { reason: upd.selfUpdateReason });
  }
  if ($('#btn-pop-upd-install')) {
    $('#btn-pop-upd-install').hidden = !(avail && canSelf);
    $('#btn-pop-upd-install').textContent = t(staged ? 'ui.upd.install_ready' : 'ui.upd.install');
  }
  if ($('#btn-pop-upd-stage')) {
    $('#btn-pop-upd-stage').hidden = !(avail && canSelf && !staged);
  }
  const hasNotes = !!(upd.releaseNotes || (Array.isArray(upd.releases) && upd.releases.length > 0));
  if ($('#btn-pop-upd-notes')) {
    $('#btn-pop-upd-notes').hidden = !(upd.releaseUrl || hasNotes);
    if (upd.releaseUrl) $('#btn-pop-upd-notes').href = upd.releaseUrl;
  }
  if ($('#btn-pop-upd-rollback')) {
    const rbPop = upd.rollback && upd.rollback.available ? upd.rollback : null;
    $('#btn-pop-upd-rollback').hidden = !rbPop;
    if (rbPop) $('#btn-pop-upd-rollback').textContent = t('ui.upd.rollback_btn', { ver: rbPop.previousVersion });
  }
  const okBanner = $('#bandeau-updated-ok');
  if (okBanner) {
    const showOk = !!upd.justUpdatedFrom && upd.justUpdatedFrom !== curVer && !updJustUpdatedDismissed;
    if (showOk && okBanner.hidden) setTimeout(() => $('#btn-updated-ok-close')?.click(), ALERTE_VUE_MS);
    okBanner.hidden = !showOk;
    if (showOk && $('#updated-ok-txt')) {
      $('#updated-ok-txt').textContent = t('ui.upd.just_updated', { from: upd.justUpdatedFrom, to: curVer || '?' });
    }
  }
  if ($('#upd-current-ver')) $('#upd-current-ver').textContent = t('ui.upd.current_version', { ver: curVer || '?' });
  if ($('#upd-behind-badge')) {
    const behind = Number(upd.releasesBehind || 0);
    $('#upd-behind-badge').hidden = !(avail && behind > 1);
    if (avail && behind > 1) $('#upd-behind-badge').textContent = t('ui.upd.behind_badge', { count: behind });
  }
  if ($('#upd-staged-pill')) {
    $('#upd-staged-pill').hidden = !staged;
    if (staged) $('#upd-staged-pill').textContent = t('ui.upd.staged_ready', { ver: upd.stagedVersion });
  }
  if ($('#upd-status-txt')) {
    $('#upd-status-txt').textContent = upd.error ? upd.error
      : avail ? t('ui.upd.available', { latest: upd.latestVersion })
      : t('ui.upd.up_to_date', { ver: curVer || '?' });
  }
  const metaEl = $('#upd-meta-txt');
  if (metaEl) {
    const bits = [];
    if (avail && (upd.publishedAt || upd.assetSize)) {
      const dt = upd.publishedAt ? String(upd.publishedAt).slice(0, 10) : '-';
      const sz = upd.assetSize ? formatBytesHuman(upd.assetSize) : '-';
      const sha = upd.sha256Available ? 'OK' : '-';
      bits.push(t('ui.upd.meta_line', { date: dt, size: sz, sha }));
    }
    if (upd.checkedAt) {
      const d = new Date(upd.checkedAt);
      const hhmm = Number.isNaN(d.getTime()) ? String(upd.checkedAt).slice(11, 16) : d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
      bits.push(t('ui.upd.last_checked', { time: hhmm }));
    }
    metaEl.hidden = bits.length === 0;
    metaEl.textContent = bits.join(' · ');
    if ($('#topbar-upd-meta')) {
      $('#topbar-upd-meta').hidden = bits.length === 0;
      $('#topbar-upd-meta').textContent = bits.join(' · ');
    }
  }
  const warnEl = $('#upd-self-warn');
  if (warnEl) {
    const showWarn = avail && !canSelf && !!upd.selfUpdateReason;
    warnEl.hidden = !showWarn;
    if (showWarn) warnEl.textContent = t('ui.upd.cannot_self_update', { reason: upd.selfUpdateReason });
  }
  if ($('#btn-upd-stage')) {
    $('#btn-upd-stage').hidden = !(avail && canSelf && !staged);
  }
  if ($('#btn-upd-install')) {
    $('#btn-upd-install').hidden = !(avail && canSelf);
    $('#btn-upd-install').textContent = t(staged ? 'ui.upd.install_ready' : 'ui.upd.install');
  }
  const rbBtn = $('#btn-upd-rollback');
  if (rbBtn) {
    const rb = upd.rollback && upd.rollback.available ? upd.rollback : null;
    rbBtn.hidden = !rb;
    if (rb) rbBtn.textContent = t('ui.upd.rollback_btn', { ver: rb.previousVersion });
  }
  if (upd.prefs) {
    const chSel = $('#upd-channel');
    if (chSel && document.activeElement !== chSel) chSel.value = upd.prefs.channel === 'prerelease' ? 'prerelease' : 'stable';
    const frSel = $('#upd-freq');
    if (frSel && document.activeElement !== frSel) {
      frSel.value = String(upd.prefs.autoCheck ? (upd.prefs.checkIntervalHours ?? 6) : 0);
    }
    const adCb = $('#upd-auto-download');
    if (adCb && document.activeElement !== adCb) adCb.checked = !!upd.prefs.autoDownload;
  }
  if ($('#upd-notes-link')) {
    $('#upd-notes-link').hidden = !(upd.releaseUrl || hasNotes);
    if (upd.releaseUrl) $('#upd-notes-link').href = upd.releaseUrl;
  }
  if ($('#upd-notes-box')) {
    const showNotes = !!(hasNotes && (avail || $('#carte-mises-a-jour')?.open));
    $('#upd-notes-box').hidden = !showNotes;
    if ($('#upd-notes-tech')) $('#upd-notes-tech').checked = changelogShowTech;
    if (showNotes) {
      rendreNotesDansConteneur($('#upd-notes-view'), upd, { limit: avail ? 6 : 3 });
    }
  }
  if ($('#modal-changelog') && !$('#modal-changelog').hidden) {
    majModalChangelog();
  }
  if ($('#credits-version') && curVer) $('#credits-version').textContent = t('ui.credits.version_label', { ver: curVer });
  const sumBadge = $('#upd-summary-badge');
  if (sumBadge) {
    const hasErr = !!upd.error;
    sumBadge.classList.toggle('avail', avail);
    sumBadge.classList.toggle('err', !avail && hasErr);
    sumBadge.textContent = avail
      ? t('ui.upd.badge_new', { latest: upd.latestVersion })
      : hasErr
        ? `v${curVer || '?'} · ⚠ ${t('ui.upd.badge_err')}`
        : `v${curVer || '?'} · ✓ ${t('ui.upd.badge_ok')}`;
  }
  if (avail && updCarteOuverte !== upd.latestVersion && $('#carte-mises-a-jour')) {
    updCarteOuverte = upd.latestVersion;   // opened once per version: folding it back must hold
    $('#carte-mises-a-jour').open = true;
  }
  if ($('#reglages-nav-upd-dot')) $('#reglages-nav-upd-dot').hidden = !avail;
}

let updCarteOuverte = '';
async function sauverPrefsUpdate() {
  const channel = $('#upd-channel')?.value || 'stable';
  const freqVal = Number($('#upd-freq')?.value ?? 6);
  const autoDownload = !!$('#upd-auto-download')?.checked;
  try {
    const r = await api('update/prefs', {
      channel,
      autoCheck: freqVal > 0,
      checkIntervalHours: freqVal,
      autoDownload,
    });
    if (r && r.update) majAffichageUpdate(r.update);
    if (r && !r.ok) toast(r.message || t('ui.err.request_failed'), true);
  } catch (e) {
    toast(e.message, true);
  }
}

async function preTelechargerMiseAJour(btn) {
  await avecChargement(btn, async () => {
    try {
      const r = await api('update/stage', {});
      if (r && r.progress) majProgressionUpdate(r.progress);
      if (r && r.ok) demarrerSuiviProgressionUpdate();
      else toast((r && r.message) || t('ui.err.request_failed'), true);
    } catch (e) {
      toast(e.message, true);
    }
  });
}

async function verifierMiseAJour(btn) {
  const orig = btn ? btn.textContent : '';
  if (btn) btn.textContent = t('ui.upd.checking');
  await avecChargement(btn, async () => {
    try {
      const upd = await api('update/check', {});
      updateDismissedVer = '';
      sessionStorage.removeItem('upd_dismissed');
      sauverPrefs({ dismissedUpdate: null });
      majAffichageUpdate(upd);
      if (upd.error) toast(upd.error, true);
      else if (upd.updateAvailable) toast(t('ui.upd.available', { latest: upd.latestVersion }));
      else toast(t('ui.upd.up_to_date', { ver: upd.currentVersion || appVersion || '?' }));
    } catch (e) { toast(e.message, true); }
  });
  if (btn) btn.textContent = t('ui.upd.check') || orig;
}

async function installerMiseAJour(btn, opts) {
  const stayOnTab = Boolean(opts && opts.stayOnTab);
  const execInstall = async () => {
    await avecChargement(btn, async () => {
      try {
        if (!stayOnTab) ouvrirSectionMisesAJour();
        toast(t('ui.upd.installing'));
        const r = await api('update/install', {});
        if (r && r.progress) majProgressionUpdate(r.progress);
        if (r && r.ok) {
          demarrerSuiviProgressionUpdate();
        } else {
          toast((r && r.message) || t('ui.err.request_failed'), true);
        }
      } catch (e) {
        toast(e.message, true);
      }
    });
  };
  if (dernierMcp && dernierMcp.enMarche) {
    confirmerAction(t('ui.upd.confirm_running', { latest: (dernierUpdate && dernierUpdate.latestVersion) || '' }), execInstall);
    return;
  }
  await execInstall();
}

async function rollbackMiseAJour(btn) {
  const prevVer = dernierUpdate && dernierUpdate.rollback && dernierUpdate.rollback.previousVersion;
  if (!prevVer) return;
  confirmerAction(t('ui.upd.rollback_confirm', { ver: prevVer }), () => avecChargement(btn, async () => {
    try {
      const r = await api('update/rollback', {});
      if (r && r.progress) majProgressionUpdate(r.progress);
      if (r && r.ok) demarrerSuiviProgressionUpdate();
      else toast((r && r.message) || t('ui.err.request_failed'), true);
    } catch (e) {
      toast(e.message, true);
    }
  }));
}

// ---- Integrate tab (lazy-loaded native ES module: interface/modules/integrate.js) ----
async function rendrePanneauIntegrer() {
  if (!_integrerModPromise) _integrerModPromise = import('./modules/integrate.js');
  const mod = await _integrerModPromise;
  return mod.rendrePanneauIntegrer({
    $, api, t, toast, animerCopie, creerIconeProjet, nomDossier, confirmerAction,
    JETON, instancePort, dernierMcp,
  });
}

// ---- Browser tab (lazy-loaded native ES module: interface/modules/browser.js) ----
let _navigateurModPromise = null;
async function afficherPanneauNavigateur(visible) {
  if (!visible && !_navigateurModPromise) return;
  if (readOnlyAuthMode || !Object.keys(TEXTES.en || {}).length) return;
  if (!_navigateurModPromise) _navigateurModPromise = import('./modules/browser.js');
  const mod = await _navigateurModPromise;
  mod.showBrowserPanel(ongletActuel === 'navigateur', { $, api, t, toast, confirmerAction, JETON, agentsDeLOnglet, titreDiscussion, couleurAgent, duree: formaterDureeCompacte });
}

// ---- Modular Embed Runtime (?widget=<id>, ?modules=a,b,c, postMessage bridge, auto-resize) ----
function emettreEmbedEvent(type, payload = {}) {
  if (!EMBED_MODE || window.parent === window) return;
  try {
    window.parent.postMessage({ type, group: URL_GROUP || undefined, ...payload }, '*');
  } catch {}
}

function majEmbedMiniBar(m) {
  if (URL_CHROME !== 'minimal') return;
  const titleEl = $('#embed-mini-title');
  const dotEl = $('#embed-mini-dot');
  const roEl = $('#embed-mini-ro');
  const selEl = $('#embed-mini-select');
  const openEl = $('#embed-mini-open');
  if (roEl) roEl.hidden = !readOnlyAuthMode;
  if (openEl) openEl.href = location.origin + '/?tab=' + encodeURIComponent(ongletActuel || 'studio');
  if (!m) return;
  if (titleEl) titleEl.textContent = m.enMarche ? nomDossier(m.dossier) : 'rebound-mcp';
  majIconeProjetEl($('#embed-mini-ico'), m.enMarche ? (m.dossier || '') : '');
  if (dotEl) dotEl.style.background = m.enMarche ? 'var(--ok)' : 'var(--off)';
  const insts = m.instances || [];
  if (selEl) {
    selEl.hidden = insts.length < 2;
    if (insts.length >= 2) {
      const sig = insts.map(i => `${i.port}:${i.dossier}`).join('|');
      if (selEl.dataset.sig !== sig) {
        selEl.dataset.sig = sig;
        selEl.replaceChildren(...insts.map(i => new Option(nomDossier(i.dossier), String(i.port), i.port === instancePort, i.port === instancePort)));
      } else {
        selEl.value = String(instancePort);
      }
      if (!selEl._bound) {
        selEl._bound = true;
        selEl.addEventListener('change', () => {
          const p = Number(selEl.value);
          if (p && p !== instancePort) {
            choisirProjet(p, { memoriser: false });
            sonder();
            sonderScene();
            emettreEmbedEvent('rebound:project-change', { port: p });
          }
        });
      }
    }
  }
}

let composerMounted = false;
function activerCompositionModules(mods) {
  if (composerMounted || !mods.length) return;
  composerMounted = true;
  document.body.classList.add('widget-compose');
  const grid = $('#embed-composer-grid');
  if (!grid) return;
  grid.hidden = false;
  if (URL_LAYOUT === 'cols') grid.classList.add('layout-cols');
  else if (URL_LAYOUT === 'rows') grid.classList.add('layout-rows');

  const mountMap = {
    'live-strip': { el: '#mcp-direct', title: 'ui.integrate.w_live_strip', cls: 'mod-compact' },
    kpis: { el: '#mcp-kpis', title: 'ui.integrate.w_kpis', cls: 'mod-compact' },
    projects: { el: '#carte-permanentes', title: 'ui.integrate.w_projects', cls: '' },
    editor: { el: '#cadre-editeur', title: 'ui.integrate.w_editor', cls: 'mod-tall' },
    tree: { el: '#pane-arbre', title: 'ui.integrate.w_tree', cls: '' },
    terminal: { el: '#pane-terminal', title: 'ui.integrate.w_terminal', cls: '' },
    preview: { el: '[data-insp-panneau="apercu"]', title: 'ui.integrate.w_preview', cls: 'mod-tall', unhide: true },
    activity: { el: '[data-insp-panneau="activite"]', title: 'ui.integrate.w_activity', cls: '', unhide: true },
    changes: { el: '[data-insp-panneau="changements"]', title: 'ui.integrate.w_changes', cls: '', unhide: true },
    permissions: { el: '#carte-seance-perms', title: 'ui.integrate.w_permissions', cls: '' },
    calls: { el: '#bloc-seance-appels', title: 'ui.integrate.w_calls', cls: '', unhide: true },
  };
  const frag = document.createDocumentFragment();
  for (const id of mods) {
    const spec = mountMap[id];
    if (!spec) continue;
    const node = $(spec.el);
    if (!node) continue;
    if (spec.unhide) node.hidden = false;
    const card = Object.assign(document.createElement('div'), { className: `embed-mod-card ${spec.cls || ''}`.trim() });
    if (URL_CHROME !== 'none') {
      const head = Object.assign(document.createElement('div'), { className: 'embed-mod-head', textContent: t(spec.title) });
      card.append(head);
    }
    const body = Object.assign(document.createElement('div'), { className: 'embed-mod-body' });
    body.append(node);
    card.append(body);
    frag.append(card);
  }
  grid.replaceChildren(frag);
}

function appliquerModeEmbedModulaire() {
  if (URL_MODULES.length) {
    ouvrirOnglet('studio', false);
    activerCompositionModules(URL_MODULES);
    return;
  }
  if (!URL_WIDGET || URL_WIDGET === 'full') return;

  const studioWidgets = new Set(['studio', 'editor', 'terminal', 'tree', 'preview', 'activity', 'changes', 'live-strip', 'multi']);
  const sessionWidgets = new Set(['kpis', 'permissions', 'calls']);

  if (URL_WIDGET === 'doctor') {
    ouvrirOnglet('lancer', false);
    document.body.classList.add('widget-single', 'widget-doctor');
    window.ouvrirDoctor();
    return;
  }
  if (URL_WIDGET === 'projects') {
    ouvrirOnglet('lancer', false);
    document.body.classList.add('widget-single', 'widget-projects');
    return;
  }
  if (sessionWidgets.has(URL_WIDGET)) {
    ouvrirOnglet('studio', false);
    document.body.classList.add('widget-single', `widget-${URL_WIDGET}`);
    if (URL_WIDGET === 'calls') {
      voirFil = true;
      ongletInspecteur = 'activite';
      window.setActiviteVue?.('appels', false);
      majDispositionStudio();
    } else {
      ouvrirSeanceTiroir(true);
    }
    return;
  }
  if (studioWidgets.has(URL_WIDGET)) {
    ouvrirOnglet('studio', false);
    if (URL_WIDGET !== 'studio') {
      document.body.classList.add('widget-single', `widget-${URL_WIDGET}`);
    }
    if (URL_WIDGET === 'tree') voirArbre = true;
    else if (URL_WIDGET === 'terminal') voirTerminal = true;
    else if (URL_WIDGET === 'preview') { voirFil = true; ongletInspecteur = 'apercu'; }
    else if (URL_WIDGET === 'activity') { voirFil = true; ongletInspecteur = 'activite'; }
    else if (URL_WIDGET === 'changes') { voirFil = true; ongletInspecteur = 'changements'; }
    else if (URL_WIDGET === 'multi') {
      vueMultiPref = true;
      if (['grid', 'cols', 'rows'].includes(URL_LAYOUT)) vueMultiLayout = URL_LAYOUT;
      basculerVueMulti(true, false);
    }
    if (URL_PANES) {
      const set = new Set(URL_PANES.split(',').map(s => s.trim()));
      voirArbre = set.has('tree') || set.has('files');
      voirTerminal = set.has('terminal');
      voirFil = set.has('inspector') || set.has('preview') || set.has('activity') || set.has('changes');
    }
    majDispositionStudio();
    majGeometrieViewport();
  }
}

function brancherPostMessageEmbed() {
  if (!EMBED_MODE) return;
  let lastH = 0;
  const pushHeight = () => {
    const h = Math.max(document.documentElement.scrollHeight, document.body.scrollHeight);
    if (Math.abs(h - lastH) > 4) {
      lastH = h;
      emettreEmbedEvent('rebound:resize', { height: h });
    }
  };
  if (typeof ResizeObserver !== 'undefined') {
    const ro = new ResizeObserver(() => requestAnimationFrame(pushHeight));
    ro.observe(document.body);
  }
  setTimeout(() => {
    emettreEmbedEvent('rebound:ready', { widget: URL_WIDGET || (URL_MODULES.length ? URL_MODULES.join(',') : 'full') });
    pushHeight();
  }, 150);

  window.addEventListener('message', ev => {
    const d = ev && ev.data;
    if (!d || typeof d !== 'object' || typeof d.type !== 'string' || !d.type.startsWith('rebound:')) return;
    if (d.type === 'rebound:open-file' && typeof d.path === 'string' && d.path) {
      ouvrirFichierParChemin(d.path);
    } else if (d.type === 'rebound:set-project') {
      if (typeof d.port === 'number' && d.port > 0 && d.port !== instancePort) {
        choisirProjet(d.port, { memoriser: false });
        sonder();
        sonderScene();
      } else if (typeof d.project === 'string' && d.project.trim()) {
        embedProjectPending = d.project.trim();
        sonder();
      }
    } else if (d.type === 'rebound:set-theme' && typeof d.theme === 'string' && d.theme) {
      appliquerTheme(d.theme);
    } else if (d.type === 'rebound:set-lang' && (d.lang === 'fr' || d.lang === 'en')) {
      langue = d.lang;
      appliquerTextes();
      sonder();
    } else if (d.type === 'rebound:set-panes' && d.panes && typeof d.panes === 'object') {
      if (typeof d.panes.tree === 'boolean') voirArbre = d.panes.tree;
      if (typeof d.panes.terminal === 'boolean') voirTerminal = d.panes.terminal;
      if (typeof d.panes.inspector === 'boolean') voirFil = d.panes.inspector;
      majDispositionStudio();
    }
  });
}

function setFiltreAppels(mode, memoriser = true) {
  filtreAppelsMode = ['all', 'errors', 'read', 'write'].includes(mode) ? mode : 'all';
  localStorage.setItem('seance_filtre_appels', filtreAppelsMode);
  if (memoriser) sauverPrefs({ callsFilter: filtreAppelsMode });
  $('#appels-tous')?.setAttribute('aria-pressed', String(filtreAppelsMode === 'all'));
  $('#appels-erreurs')?.setAttribute('aria-pressed', String(filtreAppelsMode === 'errors'));
  $('#appels-lecture')?.setAttribute('aria-pressed', String(filtreAppelsMode === 'read'));
  $('#appels-ecriture')?.setAttribute('aria-pressed', String(filtreAppelsMode === 'write'));
  if (dernierMcp) afficherAppelsFiltres(dernierMcp.derniers || []);
}

// ---- Environment detection, No-Docker fallback & 4-step Setup Guide ----
async function chargerEnv(force = false) {
  try {
    envInfo = await api(force ? 'env?refresh=1' : 'env');
  } catch {
    envInfo = envInfo || null;
  }
  majBandeauSansDocker();
  majBoutonsRaccourci();
  rendreDiagnosticMoteurs('#sandbox-env-box', false);
  if ($('#modal-guide') && !$('#modal-guide').hidden) {
    rendreDiagnosticMoteurs('#guide-env-grid', true);
    majRecoGuide();
    majSelectionGuideUI();
  }
  return envInfo;
}

function majBoutonsRaccourci() {
  const exists = !!(envInfo && envInfo.shortcutExists);
  const bSet = $('#btn-creer-raccourci');
  if (bSet) {
    bSet.textContent = exists ? t('ui.settings.shortcut_ready') : t('ui.settings.create_shortcut');
  }
  const bGuide = $('#guide-btn-shortcut');
  if (bGuide) {
    bGuide.textContent = exists ? t('ui.settings.shortcut_ready') : t('ui.guide.s4_shortcut_btn');
  }
}

async function creerRaccourciBureau(btn) {
  await avecChargement(btn, async () => {
    const r = await api('action', { nom: 'creer-raccourci' }).catch(e => ({ ok: false, message: e.message }));
    toast(r.message, !r.ok);
    if (r.env) envInfo = r.env;
    majBoutonsRaccourci();
  });
}

async function verifierTunnelDepuisGuide(btn) {
  await avecChargement(btn, async () => {
    const r = await api('action', { nom: 'verifier-tunnel', open: false }).catch(e => ({ ok: false, message: e.message }));
    if (r.env) envInfo = r.env;
    const st = $('#guide-ts-status');
    const lk = $('#guide-ts-link');
    if (st) st.textContent = r.message || '';
    const actionUrl = r.health && r.health.actionUrl ? r.health.actionUrl : '';
    if (lk) {
      lk.hidden = !actionUrl;
      if (actionUrl) lk.href = actionUrl;
    }
    toast(r.message, !r.ok);
    rendreDiagnosticMoteurs('#guide-env-grid', true);
    majRecoGuide();
  });
}

function majBandeauSansDocker() {
  const b = $('#bandeau-sans-docker');
  if (!b || !envInfo) return;
  const noDocker = !envInfo.dockerInstalled && !envInfo.dockerRunning;
  const hidden = !noDocker || (configuredSandboxEngine && configuredSandboxEngine !== 'docker');
  b.hidden = hidden;
}

function moteurEstDisponible(engine, env) {
  if (!env) return true;
  const e = (engine || 'docker').toLowerCase();
  if (e === 'none') return false;
  if (e === 'auto') return !!env.anySandboxReady;
  if (e === 'docker') return !!(env.dockerRunning || env.dockerInstalled);
  if (e === 'podman') return !!(env.podmanRunning || env.podmanInstalled);
  if (e === 'nerdctl') return !!(env.nerdctlRunning || env.nerdctlInstalled);
  if (e === 'wsl-bwrap') return !!env.wslDistroReady;
  if (e === 'bwrap') return !!env.bwrapReady;
  if (e === 'custom') return !!(configuredCustomCli || '').trim();
  return false;
}

function meilleurMoteurAlternatif(env) {
  if (!env) return '';
  if (env.recommendedEngine && env.recommendedEngine !== 'none') return env.recommendedEngine;
  if (env.podmanRunning || env.podmanInstalled) return 'podman';
  if (env.nerdctlRunning || env.nerdctlInstalled) return 'nerdctl';
  if (env.os === 'linux' && env.bwrapReady) return 'bwrap';
  if (env.os === 'windows' && env.wslDistroReady) return 'wsl-bwrap';
  if (env.dockerRunning || env.dockerInstalled) return 'docker';
  return '';
}

function construireCartesEnv(env, inGuide) {
  const curEng = ($('#c-bac_moteur')?.value || configuredSandboxEngine || 'docker').toLowerCase();
  const items = [
    {
      id: 'none',
      title: t('ui.guide.mode_direct_title'),
      status: t('ui.settings.env_always_ready'),
      cls: 'ok',
      canUse: true,
    },
    {
      id: 'docker',
      title: env.dockerVariant || 'Docker',
      status: env.dockerRunning ? t('ui.settings.env_ready') : (env.dockerInstalled ? t('ui.settings.env_installed') : t('ui.settings.env_missing')),
      cls: env.dockerRunning ? 'ok' : (env.dockerInstalled ? 'warn' : ''),
      canUse: env.dockerRunning || env.dockerInstalled,
    },
    {
      id: 'podman',
      title: 'Podman',
      status: env.podmanRunning ? t('ui.settings.env_ready') : (env.podmanInstalled ? t('ui.settings.env_installed') : t('ui.settings.env_missing')),
      cls: env.podmanRunning ? 'ok' : (env.podmanInstalled ? 'warn' : ''),
      canUse: env.podmanRunning || env.podmanInstalled,
    },
    {
      id: 'nerdctl',
      title: 'nerdctl (Rancher / Lima)',
      status: env.nerdctlRunning ? t('ui.settings.env_ready') : (env.nerdctlInstalled ? t('ui.settings.env_installed') : t('ui.settings.env_missing')),
      cls: env.nerdctlRunning ? 'ok' : (env.nerdctlInstalled ? 'warn' : ''),
      canUse: env.nerdctlRunning || env.nerdctlInstalled,
    },
  ];
  if (env.os === 'windows' || env.wslAvailable) {
    items.push({
      id: 'wsl-bwrap',
      title: `WSL2 + bubblewrap (${env.wslDistroName || 'rebound-sandbox'})`,
      status: env.wslDistroReady ? t('ui.settings.env_ready') : (env.wslAvailable ? t('ui.settings.env_installed') : t('ui.settings.env_missing')),
      cls: env.wslDistroReady ? 'ok' : (env.wslAvailable ? 'warn' : ''),
      canUse: env.wslDistroReady,
      canSetupWsl: env.wslAvailable && !env.wslDistroReady,
    });
  }
  if (env.os === 'linux' || env.bwrapInstalled) {
    items.push({
      id: 'bwrap',
      title: 'bubblewrap (Linux)',
      status: env.bwrapReady ? t('ui.settings.env_ready') : (env.bwrapInstalled ? t('ui.settings.env_installed') : t('ui.settings.env_missing')),
      cls: env.bwrapReady ? 'ok' : (env.bwrapInstalled ? 'warn' : ''),
      canUse: env.bwrapReady,
    });
  }
  items.push({
    id: 'tunnel-ts',
    title: 'Tailscale Funnel',
    status: env.tailscaleSignedIn ? `${t('ui.settings.env_ready')} (${env.tailscaleHost})` : (env.tailscaleInstalled ? t('ui.settings.env_installed') : t('ui.settings.env_missing')),
    cls: env.tailscaleSignedIn ? 'ok' : (env.tailscaleInstalled ? 'warn' : ''),
    canUse: false,
    isTunnel: true,
  });
  items.push({
    id: 'tunnel-cf',
    title: 'Cloudflare Tunnel',
    status: env.cloudflaredInstalled ? t('ui.settings.env_ready') : t('ui.settings.env_always_ready'),
    cls: 'ok',
    canUse: false,
    isTunnel: true,
  });

  return items.map(it => {
    const card = Object.assign(document.createElement('div'), { className: 'env-card' + (it.cls ? ' ' + it.cls : '') });
    const info = Object.assign(document.createElement('div'), { className: 'env-card-info' });
    const top = Object.assign(document.createElement('div'), { className: 'env-card-top' });
    top.append(
      Object.assign(document.createElement('span'), { className: 'env-dot' }),
      Object.assign(document.createElement('strong'), { textContent: it.title })
    );
    info.append(top, Object.assign(document.createElement('span'), { className: 'env-card-sub', textContent: it.status }));
    card.append(info);

    if (!inGuide && !it.isTunnel) {
      if (curEng === it.id) {
        card.append(Object.assign(document.createElement('span'), { className: 'badge-mode', textContent: t('ui.settings.env_active') }));
      } else if (it.canSetupWsl) {
        const bWsl = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn principal', textContent: t('ui.settings.env_setup_wsl') });
        bWsl.addEventListener('click', () => installerWslDepuisUi(bWsl, reglagesProjet));
        card.append(bWsl);
      } else if (it.canUse) {
        const bUse = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.settings.env_use') });
        bUse.addEventListener('click', () => avecChargement(bUse, async () => {
          const payload = { 'bac:moteur': it.id };
          if (reglagesProjet) payload._project = reglagesProjet;
          const r = await api('reglages', payload).catch(e => ({ ok: false, erreurs: [e.message] }));
          if (r.ok) {
            if (!payload._project) configuredSandboxEngine = it.id;
            etatSauve('✓ ' + r.message);
            await chargerConfig();
          } else {
            toast((r.erreurs || [r.message]).join(' — '), true);
          }
        }));
        card.append(bUse);
      }
    }
    return card;
  });
}

function rendreDiagnosticMoteurs(selector, inGuide) {
  const box = $(selector);
  if (!box) return;
  if (!envInfo) {
    box.replaceChildren(Object.assign(document.createElement('span'), { className: 'doux', textContent: t('ui.settings.env_scanning') }));
    return;
  }
  const cards = construireCartesEnv(envInfo, inGuide);
  if (inGuide) {
    box.replaceChildren(...cards);
    return;
  }
  const head = Object.assign(document.createElement('div'), { className: 'sandbox-env-head' });
  head.append(Object.assign(document.createElement('strong'), { textContent: t('ui.settings.env_title') }));
  const bRescan = Object.assign(document.createElement('button'), { type: 'button', className: 'mini-btn', textContent: t('ui.settings.env_rescan') });
  bRescan.addEventListener('click', () => avecChargement(bRescan, () => chargerEnv(true)));
  head.append(bRescan);
  const grid = Object.assign(document.createElement('div'), { className: 'env-grid' });
  grid.append(...cards);
  box.replaceChildren(head, grid);
}

async function installerWslDepuisUi(btn, projet = '') {
  await avecChargement(btn, async () => {
    const r = await api('action', { nom: 'installer-wsl' }).catch(e => ({ ok: false, message: e.message }));
    toast(r.message, !r.ok);
    if (r.env) envInfo = r.env;
    else await chargerEnv(true);
    if (r.ok) {
      const sr = await api('reglages', { 'bac:moteur': 'wsl-bwrap', ...(projet && { _project: projet }) }).catch(e => ({ ok: false, erreurs: [e.message] }));
      if (!sr.ok) toast((sr.erreurs || [sr.message]).join(' — '), true);
      else if (!projet) configuredSandboxEngine = 'wsl-bwrap';
      await chargerConfig();
    }
    rendreDiagnosticMoteurs('#sandbox-env-box', false);
    if ($('#modal-guide') && !$('#modal-guide').hidden) {
      rendreDiagnosticMoteurs('#guide-env-grid', true);
      majRecoGuide();
    }
  });
}

let noboxCtx = null;
async function lancerBacAvecSecurite(dossier, btn, permId, cardKey, setCardTransition) {
  if (!dossier) {
    ouvrirAjoutProjet(true, true);
    toast(t('srv.err.folder_missing'), true);
    return;
  }
  if (!envInfo) await chargerEnv(false);
  // The project may have its own engine: ask for its settings, the global value is only the fallback.
  const cfg = await api(`config?project=${encodeURIComponent(dossier)}`).catch(() => null);
  const duProjet = cfg && (cfg.champs || []).find(c => c.k === 'bac:moteur');
  const eng = ((duProjet && duProjet.valeur) || configuredSandboxEngine || 'docker').toLowerCase();
  if (envInfo && !moteurEstDisponible(eng, envInfo)) {
    const alt = meilleurMoteurAlternatif(envInfo);
    noboxCtx = { dossier, btn, permId, cardKey, setCardTransition, alt };
    const modal = $('#modal-sans-bac');
    if (modal) {
      if ($('#nobox-desc')) $('#nobox-desc').textContent = t('ui.nobox.desc', { engine: eng });
      const bAlt = $('#nobox-alt');
      if (bAlt) {
        bAlt.hidden = !alt || alt === eng;
        if (!bAlt.hidden) bAlt.textContent = t('ui.nobox.alt_btn', { engine: alt });
      }
      modal.hidden = false;
      return;
    }
  }
  await lancerBacDirectement(dossier, btn, cardKey, setCardTransition);
}

async function lancerBacDirectement(dossier, btn, cardKey, setCardTransition) {
  await avecChargement(btn, async () => {
    if (setCardTransition && cardKey) setCardTransition(cardKey, 'sandbox');
    try {
      const r = await api('action', { nom: 'allumer', dossier }).catch(e => ({ ok: false, message: e.message }));
      toast(r.message, !r.ok);
      await sonder();
    } finally {
      if (setCardTransition && cardKey) setCardTransition(cardKey, '');
    }
  });
}

// ---- 4-step Setup Guide ----
let guideStep = 0;
let guideSelectedMode = 'auto';
let guideContainerEngine = 'docker';
let guideSelectedTunnel = 'cloudflare';
let guideSelectedTrust = 'undoable';

function majRecoGuide() {
  const el = $('#guide-reco');
  if (!el) return;
  if (!envInfo) { el.hidden = true; return; }
  el.hidden = false;
  el.textContent = t('ui.guide.s1_reco', {
    engine: envInfo.recommendedEngine || 'none',
    tunnel: envInfo.recommendedTunnel || 'cloudflare'
  });
}

function majSelectionGuideUI() {
  for (const b of document.querySelectorAll('[data-guide-lang]')) {
    b.setAttribute('aria-pressed', String(b.dataset.guideLang === langue));
  }
  const lightCard = $('#guide-card-light');
  if (lightCard && envInfo) {
    lightCard.hidden = envInfo.os === 'macos';
  }
  for (const c of document.querySelectorAll('[data-guide-mode]')) {
    c.classList.toggle('choisi', c.dataset.guideMode === guideSelectedMode);
  }
  const contOpts = $('#guide-container-opts');
  if (contOpts) contOpts.hidden = guideSelectedMode !== 'container';
  if ($('#guide-container-engine')) $('#guide-container-engine').value = guideContainerEngine;
  if ($('#guide-custom-cli')) $('#guide-custom-cli').hidden = guideSelectedMode !== 'container' || guideContainerEngine !== 'custom';
  const wslOpts = $('#guide-wsl-opts');
  if (wslOpts) {
    wslOpts.hidden = !(guideSelectedMode === 'light' && envInfo && envInfo.os === 'windows' && envInfo.wslAvailable && !envInfo.wslDistroReady);
  }
  for (const c of document.querySelectorAll('[data-guide-tunnel]')) {
    c.classList.toggle('choisi', c.dataset.guideTunnel === guideSelectedTunnel);
  }
  const cfOpts = $('#guide-cf-opts');
  if (cfOpts) {
    cfOpts.hidden = guideSelectedTunnel !== 'cloudflare';
    const cfSt = $('#guide-cf-status');
    if (!cfOpts.hidden && cfSt) {
      cfSt.textContent = envInfo && envInfo.cloudflaredInstalled
        ? t('ui.guide.cf_status_installed')
        : t('ui.guide.cf_status_ondemand');
    }
  }
  const tsOpts = $('#guide-ts-opts');
  if (tsOpts) {
    tsOpts.hidden = guideSelectedTunnel !== 'funnel';
    if (!tsOpts.hidden && envInfo) {
      const st = $('#guide-ts-status');
      const lk = $('#guide-ts-link');
      if (envInfo.tailscaleSignedIn && envInfo.tailscaleFunnelEnabled) {
        if (st) st.textContent = t('srv.act.funnel_ready', { host: envInfo.tailscaleHost || 'ts.net' });
        if (lk) lk.hidden = true;
      } else if (!envInfo.tailscaleInstalled) {
        if (st) st.textContent = t('srv.err.ts_not_installed');
        if (lk) { lk.hidden = false; lk.href = 'https://tailscale.com/download'; }
      } else if (!envInfo.tailscaleSignedIn) {
        if (st) st.textContent = t('srv.err.ts_not_signed_in');
        if (lk) { lk.hidden = false; lk.href = 'https://login.tailscale.com/start'; }
      } else {
        if (st) st.textContent = t('srv.err.ts_funnel_disabled');
        if (lk) { lk.hidden = false; lk.href = 'https://login.tailscale.com/admin/dns'; }
      }
    }
  }
  if ($('#guide-trust-mode')) $('#guide-trust-mode').value = guideSelectedTrust;
  majBoutonsRaccourci();
}

function afficherEtapeGuide(idx) {
  guideStep = Math.max(0, Math.min(3, idx));
  for (const p of document.querySelectorAll('[data-guide-page]')) {
    p.hidden = Number(p.dataset.guidePage) !== guideStep;
  }
  for (const b of document.querySelectorAll('[data-guide-step]')) {
    const n = Number(b.dataset.guideStep);
    b.setAttribute('aria-selected', String(n === guideStep));
    b.classList.toggle('done', n < guideStep);
  }
  if ($('#guide-prev')) $('#guide-prev').hidden = guideStep === 0;
  const nextBtn = $('#guide-next');
  if (nextBtn) {
    nextBtn.hidden = guideStep === 3;
    nextBtn.textContent = t('ui.guide.next');
  }
  majSelectionGuideUI();
}

function resoudreMoteurGuide() {
  if (guideSelectedMode === 'none') return 'none';
  if (guideSelectedMode === 'auto') return 'auto';
  if (guideSelectedMode === 'light') {
    return (envInfo && envInfo.os === 'linux') ? 'bwrap' : 'wsl-bwrap';
  }
  return guideContainerEngine || 'docker';
}

async function ouvrirGuide(rescan = true) {
  const modal = $('#modal-guide');
  if (!modal) return;
  modal.hidden = false;
  if (rescan || !envInfo) await chargerEnv(rescan);

  // Pre-fill smart choices from current config or machine detection
  const curEng = (configuredSandboxEngine || 'docker').toLowerCase();
  if (onboardingDone) {
    if (curEng === 'none' || curEng === 'auto') guideSelectedMode = curEng;
    else if (curEng === 'bwrap' || curEng === 'wsl-bwrap') guideSelectedMode = 'light';
    else { guideSelectedMode = 'container'; guideContainerEngine = curEng; }
    guideSelectedTunnel = configuredTunnel || 'cloudflare';
    guideSelectedTrust = configuredTrustMode || 'undoable';
  } else {
    const rec = (envInfo && envInfo.recommendedEngine) || 'none';
    if (rec === 'none') guideSelectedMode = 'none';
    else if (rec === 'bwrap' || rec === 'wsl-bwrap') guideSelectedMode = 'light';
    else { guideSelectedMode = 'auto'; guideContainerEngine = rec; }
    guideSelectedTunnel = (envInfo && envInfo.recommendedTunnel) || 'cloudflare';
    guideSelectedTrust = 'undoable';
  }
  if ($('#guide-custom-cli')) $('#guide-custom-cli').value = configuredCustomCli || '';
  if ($('#guide-dos') && !$('#guide-dos').value.trim()) {
    $('#guide-dos').value = ($('#perm-dos')?.value || '').trim();
  }
  rendreDiagnosticMoteurs('#guide-env-grid', true);
  majRecoGuide();
  chargerDataDirUI().catch(() => {});
  afficherEtapeGuide(0);
}

let dernierDataDir = null;
let dernierDebugStatus = null;

function peindreDataDir(st) {
  if (!st) return;
  dernierDataDir = st;
  const cur = st.current || '';
  const statusTxt = st.writable
    ? t('ui.datadir.status_ok', { path: cur })
    : t('ui.datadir.status_err', { path: cur, err: st.error || 'unwritable' });
  for (const id of ['#datadir-inp', '#guide-datadir-inp']) {
    const el = $(id);
    if (el && document.activeElement !== el) el.value = cur;
    if (el) el.disabled = Boolean(st.envLocked);
  }
  const badge = $('#datadir-summary-badge');
  if (badge) badge.textContent = st.isCustom ? nomDossier(cur) : 'default';
  const s1 = $('#datadir-status-txt');
  if (s1) { s1.textContent = statusTxt; s1.style.color = st.writable ? '' : 'var(--rouge, #ef4444)'; }
  const s2 = $('#guide-datadir-status');
  if (s2) { s2.textContent = st.writable ? 'OK' : 'ERR'; s2.title = statusTxt; }
  for (const id of ['#datadir-apply', '#datadir-reset', '#guide-datadir-apply']) {
    if ($(id)) $(id).disabled = Boolean(st.envLocked);
  }
}

async function chargerDataDirUI() {
  try { peindreDataDir(await api('data-dir')); } catch {}
}

async function appliquerDataDir(targetPath, reset, migrate, btn) {
  let ok = false;
  await avecChargement(btn, async () => {
    const payload = reset ? { reset: true, migrate } : { path: targetPath, migrate };
    const r = await api('data-dir', payload).catch(e => ({ ok: false, error: e.message }));
    if (r && r.status) peindreDataDir(r.status);
    if (r && r.ok) {
      ok = true;
      const migrated = (r.result && r.result.migrated) || 0;
      toast(t('ui.datadir.saved_toast', { path: (r.result && r.result.newDir) || targetPath, count: String(migrated) }));
      await Promise.all([chargerConfig(), sonder(), chargerDebugUI()]);
    } else {
      toast((r && (r.error || r.message)) || t('ui.err.request_failed'), true);
    }
  });
  return ok;
}

async function syncGuideDataDirIfPending() {
  const inp = $('#guide-datadir-inp');
  if (!inp || inp.disabled) return true;
  const desired = String(inp.value || '').trim().replace(/^"|"$/g, '');
  if (!desired) return true;
  const current = String((dernierDataDir && dernierDataDir.current) || '').trim();
  if (current && normPath(desired) === normPath(current) && dernierDataDir && dernierDataDir.writable) {
    return true;
  }
  const r = await api('data-dir', { path: desired, migrate: true }).catch(e => ({ ok: false, error: e.message }));
  if (r && r.status) peindreDataDir(r.status);
  if (r && r.ok) {
    const migrated = (r.result && r.result.migrated) || 0;
    toast(t('ui.datadir.saved_toast', { path: (r.result && r.result.newDir) || desired, count: String(migrated) }));
    return true;
  }
  toast((r && (r.error || r.message)) || t('ui.err.request_failed'), true);
  return false;
}

let factoryResetStep = 1;
const FACTORY_WORDS = new Set(['RESET', 'REINITIALISER', 'R\u00c9INITIALISER', 'DANGER']);

function majModalFactoryReset() {
  for (const el of document.querySelectorAll('[data-fr-stage]')) {
    el.hidden = Number(el.dataset.frStage) !== factoryResetStep;
  }
  for (const ind of document.querySelectorAll('[data-fr-ind]')) {
    const n = Number(ind.dataset.frInd);
    ind.classList.toggle('actif', n === factoryResetStep);
    ind.classList.toggle('fait', n < factoryResetStep);
  }
  const errEl = $('#fr-err-txt');
  if (errEl) { errEl.hidden = true; errEl.textContent = ''; }
  const nextBtn = $('#fr-next-btn');
  const execBtn = $('#fr-exec-btn');
  if (factoryResetStep === 1) {
    if (nextBtn) { nextBtn.hidden = false; nextBtn.textContent = t('ui.factory.s1_next'); }
    if (execBtn) execBtn.hidden = true;
  } else if (factoryResetStep === 2) {
    if (nextBtn) { nextBtn.hidden = false; nextBtn.textContent = t('ui.factory.s2_next'); }
    if (execBtn) execBtn.hidden = true;
  } else {
    if (nextBtn) nextBtn.hidden = true;
    if (execBtn) {
      execBtn.hidden = false;
      const val = String($('#fr-keyword-inp')?.value || '').trim().toUpperCase();
      execBtn.disabled = !FACTORY_WORDS.has(val);
    }
  }
}

function ouvrirModalFactoryReset() {
  factoryResetStep = 1;
  if ($('#fr-check-s2')) $('#fr-check-s2').checked = false;
  if ($('#fr-keyword-inp')) $('#fr-keyword-inp').value = '';
  majModalFactoryReset();
  const m = $('#modal-factory-reset');
  if (m) m.hidden = false;
}

function fermerModalFactoryReset() {
  const m = $('#modal-factory-reset');
  if (m) m.hidden = true;
}

async function executerFactoryReset(btn) {
  const word = String($('#fr-keyword-inp')?.value || '').trim().toUpperCase();
  if (!FACTORY_WORDS.has(word)) return;
  await avecChargement(btn, async () => {
    const r = await api('factory-reset', {
      confirmStep1: true,
      confirmStep2: true,
      confirmStep3: true,
      confirmWord: word,
    }).catch(e => ({ ok: false, error: e.message }));
    if (r && r.ok) {
      try { localStorage.clear(); } catch {}
      fermerModalFactoryReset();
      const files = (r.result && r.result.removedFiles) || 0;
      const stopped = r.stoppedInstances || 0;
      toast(t('ui.factory.done_toast', { files: String(files), stopped: String(stopped) }));
      choisirPortee('');
      if (r.status) peindreDataDir(r.status);
      await Promise.all([chargerConfig(), sonder(), chargerDebugUI()]);
    } else {
      const errEl = $('#fr-err-txt');
      if (errEl) {
        errEl.textContent = (r && (r.error || r.message)) || t('ui.err.request_failed');
        errEl.hidden = false;
      }
      toast((r && (r.error || r.message)) || t('ui.err.request_failed'), true);
    }
  });
}

function peindreDebug(st) {
  if (!st) return;
  dernierDebugStatus = st;
  const badge = $('#debug-summary-badge');
  if (badge) badge.textContent = st.enabled ? t('ui.debug.badge_on') : t('ui.debug.badge_off');
  const cb = $('#debug-toggle');
  if (cb) cb.checked = Boolean(st.enabled);
  const meta = $('#debug-meta-txt');
  if (meta) {
    const kb = Math.round(((Number(st.logSize) || 0) / 1024) * 10) / 10;
    meta.textContent = `${st.logPath || 'debug.log'} (${kb} ${t('ui.unit.kb')}) · v${st.version || ''} · ${st.os || ''}/${st.arch || ''}`;
  }
  const pre = $('#debug-log-pre');
  if (pre) {
    const entries = Array.isArray(st.entries) ? st.entries : [];
    const lines = entries.length
      ? entries.map(e => `[${e.ts}] [${e.level}] [${e.scope}] ${e.message}`)
      : (Array.isArray(st.tail) ? st.tail : []);
    pre.textContent = lines.length ? lines.join('\n') : t('ui.debug.empty');
    pre.hidden = false;
  }
}

async function chargerDebugUI() {
  const lvl = ($('#debug-level') && $('#debug-level').value) || 'DEBUG';
  try { peindreDebug(await api(`debug?limit=150&level=${encodeURIComponent(lvl)}`)); } catch {}
}

function fermerGuide(markDone = true) {
  const modal = $('#modal-guide');
  if (modal) modal.hidden = true;
  if (markDone && !onboardingDone) {
    onboardingDone = true;
    localStorage.setItem('onboarding_done', '1');
    sauverPrefs({ onboardingDone: true });
  }
}

async function appliquerChoixGuide(demarrerDossier, btn) {
  await avecChargement(btn, async () => {
    const ddOk = await syncGuideDataDirIfPending();
    if (!ddOk) return;
    const moteur = resoudreMoteurGuide();
    const payload = {
      'bac:moteur': moteur,
      'easy:tunnel': guideSelectedTunnel,
      'easy:trustMode': guideSelectedTrust,
    };
    if (moteur === 'custom') {
      payload['bac:binaireConteneur'] = ($('#guide-custom-cli')?.value || '').trim();
    }
    const r = await api('reglages', payload).catch(e => ({ ok: false, erreurs: [e.message] }));
    if (!r.ok) {
      toast((r.erreurs || [r.message]).join(' — '), true);
      return;
    }
    configuredSandboxEngine = moteur;
    configuredTunnel = guideSelectedTunnel;
    configuredTrustMode = guideSelectedTrust;
    if (moteur === 'custom') configuredCustomCli = payload['bac:binaireConteneur'];
    onboardingDone = true;
    localStorage.setItem('onboarding_done', '1');
    sauverPrefs({ onboardingDone: true });

    const dos = ($('#guide-dos')?.value || '').trim().replace(/^"|"$/g, '');
    if (demarrerDossier) {
      if (!dos) {
        $('#guide-dos')?.focus();
        toast(t('srv.err.folder_missing'), true);
        return;
      }
      const addRes = await api('action', { nom: 'ajouter-permanente', dossier: dos, slug: '', demarrer: true, autostart: true }).catch(e => ({ ok: false, message: e.message }));
      if (!addRes.ok) {
        if (addRes.alreadyExists) {
          const simpleRes = await api('action', { nom: 'simple', dossier: dos }).catch(e => ({ ok: false, message: e.message }));
          if (!simpleRes.ok) {
            toast(simpleRes.message || t('srv.err.folder_missing'), true);
            await Promise.all([chargerConfig(), sonder()]);
            return;
          }
        } else {
          toast(addRes.message || t('srv.err.folder_missing'), true);
          await Promise.all([chargerConfig(), sonder()]);
          return;
        }
      }
      fermerGuide(true);
      ouvrirOnglet('lancer');
      await Promise.all([chargerConfig(), sonder()]);
      toast(t('ui.guide.s4_started'));
      return;
    }
    fermerGuide(true);
    await Promise.all([chargerConfig(), sonder()]);
    toast(t('ui.guide.s4_saved'));
  });
}

// ---- Startup ----
let themeBranche = false, langueBranche = false, prefsInitialisees = false, scopeBranche = false;
function majBoutonProjetActifReglages() {
  const btn = $('#btn-scope-active-proj');
  if (!btn) return;
  const activeDir = (dernierMcp && dernierMcp.enMarche && dernierMcp.dossier) ? dernierMcp.dossier : '';
  const show = !reglagesProjet && !!activeDir;
  btn.hidden = !show;
  if (!show) return;
  const name = nomDossier(activeDir);
  if (btn.dataset.dossier !== activeDir || btn.dataset.lang !== langue) {
    btn.dataset.dossier = activeDir;
    btn.dataset.lang = langue;
    btn.title = t('ui.settings.edit_active_project_title');
    btn.replaceChildren(
      creerIconeProjet(activeDir, 'scope-quick-ico', 14),
      Object.assign(document.createElement('span'), { textContent: t('ui.settings.edit_active_project', { name }) })
    );
  }
}
function majBarrePorteeReglages(cfg) {
  reglagesProjetsListe = Array.isArray(cfg.projects) ? cfg.projects : [];
  const isProj = cfg.scope === 'project' && !!cfg.project;
  if (isProj) choisirPortee(cfg.project);
  const projNom = isProj ? nomDossier(reglagesProjet) : '';
  const panReg = $('#panneau-reglages');
  if (panReg) panReg.classList.toggle('scope-projet', isProj);
  const banner = $('#reglages-scope-banner');
  if (banner) banner.dataset.scope = isProj ? 'project' : 'global';
  const modeBadge = $('#scope-mode-badge');
  if (modeBadge) modeBadge.textContent = t(isProj ? 'ui.settings.scope_badge_project' : 'ui.settings.scope_badge_global');
  majIconeProjetEl($('#scope-banner-ico'), isProj ? reglagesProjet : '');
  const titleEl = $('#scope-banner-title');
  if (titleEl) titleEl.textContent = isProj ? t('ui.settings.scope_editing_project', { name: projNom }) : t('ui.settings.scope_global');
  const pathEl = $('#scope-banner-path');
  if (pathEl) {
    pathEl.hidden = !isProj;
    if (isProj) { pathEl.textContent = reglagesProjet; pathEl.title = reglagesProjet; }
  }
  const tabBadge = $('#badge-reglages-proj');
  if (tabBadge) {
    tabBadge.hidden = !isProj;
    if (isProj) { tabBadge.textContent = projNom; tabBadge.title = reglagesProjet; }
  }
  if ($('#btn-scope-global')) $('#btn-scope-global').hidden = !isProj;
  majBoutonProjetActifReglages();
  if ($('#btn-restaurer-global')) $('#btn-restaurer-global').hidden = isProj;
  const sel = $('#select-scope-projet');
  if (sel) {
    sel.replaceChildren();
    sel.add(new Option(t('ui.settings.scope_global'), '', false, !isProj));
    for (const p of reglagesProjetsListe) {
      const ovTxt = p.overrideCount > 0 ? ` (⚙ ${p.overrideCount})` : '';
      const slugTxt = p.slug ? ` /${p.slug}` : '';
      sel.add(new Option(`${p.name}${slugTxt}${ovTxt}`, p.path, false, isProj && normPath(p.path) === normPath(reglagesProjet)));
    }
  }
  const pill = $('#scope-override-pill');
  if (pill) {
    pill.hidden = !isProj;
    if (isProj) {
      const n = Number(cfg.overrideCount || 0);
      pill.textContent = n > 0 ? t('ui.settings.scope_overrides_count', { count: n }) : t('ui.settings.scope_overrides_none');
      pill.classList.toggle('badge-proj-ov', n > 0);
    }
  }
  if ($('#scope-hint')) {
    $('#scope-hint').textContent = t(isProj ? 'ui.settings.scope_hint_project' : 'ui.settings.scope_hint_global');
  }
  if ($('#wrap-filtre-modifies')) $('#wrap-filtre-modifies').hidden = !isProj;
  if ($('#btn-reset-all-projet')) {
    $('#btn-reset-all-projet').hidden = !isProj || Number(cfg.overrideCount || 0) === 0;
  }
  if ($('#reglages-project-tools')) $('#reglages-project-tools').hidden = false;
  if ($('#reglages-clone')) $('#reglages-clone').hidden = !isProj;
  const inheritBtn = document.querySelector('[data-preset="inherit"]');
  if (inheritBtn) inheritBtn.hidden = !isProj;
  const cloneSel = $('#select-clone-projet');
  if (cloneSel) {
    cloneSel.replaceChildren();
    cloneSel.add(new Option(t('ui.settings.clone_placeholder'), ''));
    for (const p of reglagesProjetsListe) {
      if (isProj && normPath(p.path) === normPath(reglagesProjet)) continue;
      if (p.overrideCount > 0) {
        cloneSel.add(new Option(`${p.name} (⚙ ${p.overrideCount})`, p.path));
      }
    }
    if ($('#btn-clone-projet')) $('#btn-clone-projet').disabled = cloneSel.options.length <= 1;
  }
  if (!scopeBranche) {
    scopeBranche = true;
    sel?.addEventListener('change', async () => {
      choisirPortee(sel.value);
      filtreModifiesSeulement = false;
      if ($('#cb-filtre-modifies')) $('#cb-filtre-modifies').checked = false;
      await chargerConfig();
    });
    $('#btn-scope-global')?.addEventListener('click', async () => {
      if (!reglagesProjet) return;
      choisirPortee('');
      filtreModifiesSeulement = false;
      if ($('#cb-filtre-modifies')) $('#cb-filtre-modifies').checked = false;
      await chargerConfig();
    });
    $('#btn-scope-active-proj')?.addEventListener('click', async () => {
      const activeDir = (dernierMcp && dernierMcp.enMarche && dernierMcp.dossier) ? dernierMcp.dossier : '';
      if (!activeDir) return;
      await ouvrirReglagesProjet(activeDir);
    });
    $('#cb-filtre-modifies')?.addEventListener('change', ev => {
      filtreModifiesSeulement = !!ev.currentTarget.checked;
      filtrerReglages();
    });
    $('#btn-reset-all-projet')?.addEventListener('click', () => {
      const projet = reglagesProjet;
      if (!projet) return;
      confirmerAction(t('ui.settings.reset_all_confirm', { name: nomDossier(projet) }), async () => {
        const r = await api('reglages', { _project: projet, _resetAll: true }).catch(e => ({ ok: false, erreurs: [e.message] }));
        if (r.ok) { etatSauve('✓ ' + r.message); await chargerConfig(); sonder(); }
        else toast((r.erreurs || [r.message]).join(' — '), true);
      });
    });
    for (const b of document.querySelectorAll('[data-preset]')) {
      b.addEventListener('click', () => {
        const preset = b.dataset.preset, projet = reglagesProjet;
        if (preset === 'inherit' && !projet) return;
        const runPreset = () => avecChargement(b, async () => {
          const body = projet ? { _project: projet, _preset: preset } : { _preset: preset };
          const r = await api('reglages', body).catch(e => ({ ok: false, erreurs: [e.message] }));
          if (r.ok) { etatSauve('✓ ' + r.message); await chargerConfig(); sonder(); }
          else toast((r.erreurs || [r.message]).join(' — '), true);
        });
        if (preset === 'unrestricted') {
          confirmerAction(t('ui.settings.preset_unrestricted_confirm'), runPreset, { always: true });
          return;
        }
        if (preset === 'inherit') {
          confirmerAction(t('ui.settings.reset_all_confirm', { name: nomDossier(projet) }), runPreset);
          return;
        }
        runPreset();
      });
    }
    $('#btn-clone-projet')?.addEventListener('click', () => {
      const src = ($('#select-clone-projet')?.value || '').trim();
      const projet = reglagesProjet;
      if (!projet || !src) return;
      const b = $('#btn-clone-projet');
      confirmerAction(t('ui.settings.clone_confirm', { name: nomDossier(projet), from: nomDossier(src) }), () => avecChargement(b, async () => {
        const r = await api('reglages', { _project: projet, _cloneFrom: src }).catch(e => ({ ok: false, erreurs: [e.message] }));
        if (r.ok) { etatSauve('✓ ' + r.message); await chargerConfig(); sonder(); }
        else toast((r.erreurs || [r.message]).join(' — '), true);
      }));
    });
  }
}

let configDemandee = 0;
async function chargerConfig() {
  const demande = ++configDemandee, rangVu = rangReglages;
  const scrollSnap = getScrollPanneauActif();
  const endpoint = reglagesProjet ? `config?project=${encodeURIComponent(reglagesProjet)}` : 'config';
  const cfg = await api(endpoint);
  if (demande !== configDemandee) return;   // a newer request is on its way: this answer may be another project's
  if (cfg && cfg.readOnlyAuth) {
    readOnlyAuthMode = true;
    document.body.classList.add('embed-readonly');
  }
  appVersion = cfg.version || appVersion || '';
  if ($('#brand-version') && appVersion) {
    const updRef = cfg.update || dernierUpdate;
    const updAvail = Boolean(updRef && updRef.updateAvailable && updRef.latestVersion);
    $('#brand-version').textContent = updAvail ? `v${appVersion} ↑` : 'v' + appVersion;
    $('#brand-version').classList.toggle('has-update', updAvail);
    $('#brand-version').hidden = false;
  }
  aFfmpeg = cfg.ffmpeg;
  ({ langue: cfg.langue } = avecChoixRecents('langue', { langue: cfg.langue }, rangVu));
  ({ favoris: cfg.favoris } = avecChoixRecents('favoris', { favoris: cfg.favoris }, rangVu));
  ({ id: cfg.theme } = avecChoixRecents('theme', { id: cfg.theme }, rangVu));
  if (!URL_LANG && cfg.langue) { langue = cfg.langue; localStorage.setItem('langue', langue); }
  if (Array.isArray(cfg.favoris)) {
    favorisDossiers = cfg.favoris;
    localStorage.setItem('dossiers_favoris', JSON.stringify(favorisDossiers));
  }
  if (cfg.prefs) {
    const p = avecChoixRecents('prefs', cfg.prefs, rangVu);
    if (!prefsInitialisees) {
      prefsInitialisees = true;
      if (!URL_TAB && typeof p.activeTab === 'string' && ORDRE_ONGLETS.includes(p.activeTab)) {
        localStorage.setItem('onglet', p.activeTab);
        ouvrirOnglet(p.activeTab, false);
      }
      if (!URL_INSTANCE && typeof p.selectedPort === 'number' && p.selectedPort > 0 && p.selectedPort !== instancePort) {
        choisirProjet(p.selectedPort, { memoriser: false });
        localStorage.setItem('instance_port', String(instancePort));
      }
    }
    if (!URL_DENSITY && typeof p.density === 'string') {
      densiteCompacte = p.density === 'compact';
      localStorage.setItem('densite', densiteCompacte ? 'compact' : 'comfort');
    }
    if (typeof p.reducedMotion === 'boolean') {
      animationsReduites = p.reducedMotion;
      localStorage.setItem('reduced_motion', animationsReduites ? '1' : '0');
    }
    if (typeof p.notifSound === 'boolean') {
      notifsActives = p.notifSound;
      localStorage.setItem('notif_sound', notifsActives ? '1' : '0');
    }
    if (typeof p.notifOnAgentAsk === 'boolean') {
      notifAgentAsk = p.notifOnAgentAsk;
      localStorage.setItem('notif_agent_ask', notifAgentAsk ? '1' : '0');
    }
    if (typeof p.confirmDestructive === 'boolean') {
      confirmDestructive = p.confirmDestructive;
      localStorage.setItem('confirm_destructive', confirmDestructive ? '1' : '0');
    }
    if (typeof p.agentIdleAlertMin === 'number' && Number.isFinite(p.agentIdleAlertMin)) {
      agentIdleAlertMin = Math.max(0, Math.min(120, Math.round(p.agentIdleAlertMin)));
      localStorage.setItem('agent_idle_alert_min', String(agentIdleAlertMin));
    }
    if (typeof p.studioMulti === 'boolean') {
      vueMultiPref = p.studioMulti;
      localStorage.setItem('studio_vue_multi', vueMultiPref ? '1' : '0');
    }
    if (typeof p.studioMultiLayout === 'string' && ['grid', 'cols', 'rows'].includes(p.studioMultiLayout)) {
      vueMultiLayout = p.studioMultiLayout;
      localStorage.setItem('studio_multi_layout', vueMultiLayout);
    }
    if (typeof p.studioMultiActiveOnly === 'boolean') {
      vueMultiActifsSeulement = p.studioMultiActiveOnly;
      localStorage.setItem('studio_multi_actifs', vueMultiActifsSeulement ? '1' : '0');
    }
    if (typeof p.studioIdeMode === 'boolean') {
      studioIdePref = p.studioIdeMode;
      localStorage.setItem('studio_ide_mode', studioIdePref ? '1' : '0');
    }
    if (typeof p.showTree === 'boolean') {
      voirArbre = p.showTree;
      localStorage.setItem('studio_arbre', voirArbre ? '1' : '0');
    }
    if (typeof p.showTerminal === 'boolean') {
      voirTerminal = p.showTerminal;
      localStorage.setItem('studio_terminal', voirTerminal ? '1' : '0');
    }
    if (typeof p.showInspector === 'boolean') {
      voirFil = p.showInspector;
      localStorage.setItem('studio_fil', voirFil ? '1' : '0');
    }
    if (typeof p.showCursor === 'boolean') {
      voirCurseur = p.showCursor;
      localStorage.setItem('studio_curseur', voirCurseur ? '1' : '0');
    }
    if (typeof p.studioSpeed === 'number' && Number.isFinite(p.studioSpeed)) {
      vitesseStudio = p.studioSpeed;
      localStorage.setItem('studio_vitesse', String(vitesseStudio));
    }
    if (p.editorMode === 'code' || p.editorMode === 'diff') {
      modeEditeur = p.editorMode;
      localStorage.setItem('studio_mode', modeEditeur);
    }
    if (typeof p.editorWrap === 'boolean') {
      wrapEditeur = p.editorWrap;
      localStorage.setItem('studio_wrap', wrapEditeur ? '1' : '0');
    }
    if (typeof p.editorFontSize === 'number' && Number.isFinite(p.editorFontSize)) {
      taillePoliceEd = Math.max(10, Math.min(20, p.editorFontSize));
      localStorage.setItem('studio_font', String(taillePoliceEd));
    }
    if (typeof p.cameraRatio === 'string' && ['auto', '16:9', '9:16'].includes(p.cameraRatio)) {
      ratioCamera = p.cameraRatio;
      localStorage.setItem('studio_ratio', ratioCamera);
    }
    if (typeof p.inspectorTab === 'string' && ['apercu', 'activite', 'changements'].includes(p.inspectorTab)) {
      ongletInspecteur = p.inspectorTab;
      localStorage.setItem('studio_insp', ongletInspecteur);
    }
    if (typeof p.previewViewport === 'string' && ['desktop', 'tablet', 'mobile'].includes(p.previewViewport)) {
      viewportApercu = p.previewViewport;
      localStorage.setItem('studio_vp', viewportApercu);
    }
    if (typeof p.treeWidth === 'string' && /^\d+(?:\.\d+)?px$/.test(p.treeWidth)) {
      localStorage.setItem('studio_arbre_w', p.treeWidth);
    }
    if (typeof p.inspectorWidth === 'string' && /^\d+(?:\.\d+)?px$/.test(p.inspectorWidth)) {
      localStorage.setItem('studio_fil_w', p.inspectorWidth);
    }
    if (typeof p.terminalHeight === 'string' && /^\d+(?:\.\d+)?px$/.test(p.terminalHeight)) {
      localStorage.setItem('studio_term_h', p.terminalHeight);
    }
    if (typeof p.treeModifiedOnly === 'boolean') {
      setFiltreArbreModifies(p.treeModifiedOnly, false);
    }
    if (typeof p.callsFilter === 'string' && ['all', 'errors', 'read', 'write'].includes(p.callsFilter)) {
      setFiltreAppels(p.callsFilter, false);
    }
    if (Array.isArray(p.collapsedSections)) {
      sectionsRepliees = p.collapsedSections;
      localStorage.setItem('sections_repliees', JSON.stringify(sectionsRepliees));
    }
    if (typeof p.dismissedUpdate === 'string') {
      updateDismissedVer = p.dismissedUpdate;
      sessionStorage.setItem('upd_dismissed', updateDismissedVer);
    }
    if (typeof p.onboardingDone === 'boolean') {
      onboardingDone = p.onboardingDone;
      localStorage.setItem('onboarding_done', onboardingDone ? '1' : '0');
    }
    if (p.settingsView === 'essential' || p.settingsView === 'all') {
      settingsView = p.settingsView;
      localStorage.setItem('settings_view', settingsView);
    }
    if (typeof p.projectsSort === 'string' && PROJ_TRIS.includes(p.projectsSort)) {
      projTri = p.projectsSort;
      localStorage.setItem('proj_tri', projTri);
    }
  }
  appliquerPrefsUI();
  majDispositionStudio();
  majVueMultiUI(false);
  hostTasksListe = Array.isArray(cfg.hostTasks) ? cfg.hostTasks : [];
  mcpServersListe = Array.isArray(cfg.mcpServers) ? cfg.mcpServers : [];
  discoveredMcpListe = Array.isArray(cfg.discoveredMcpServers) ? cfg.discoveredMcpServers : [];
  computerUsePresetsListe = Array.isArray(cfg.computerUsePresets) ? cfg.computerUsePresets : [];
  computerUseEnvInfo = cfg.computerUseEnv || null;
  lspServersListe = Array.isArray(cfg.lspServers) ? cfg.lspServers : [];
  detectedLspListe = Array.isArray(cfg.detectedLspServers) ? cfg.detectedLspServers : [];

  for (const b of document.querySelectorAll('[data-lang-choice]')) {
    b.setAttribute('aria-pressed', String(b.dataset.langChoice === langue));
  }
  if (!langueBranche) {
    langueBranche = true;
    for (const b of document.querySelectorAll('[data-lang-choice]')) {
      b.addEventListener('click', async () => {
        const next = b.dataset.langChoice;
        if (!next || next === langue) return;
        langue = next; localStorage.setItem('langue', langue); appliquerTextes();
        try { await garderPreference('langue', { langue }); await Promise.all([chargerConfig(), sonder()]); }
        catch (e) { toast(e.message, true); }
      });
    }
  }
  const themeChoisi = (URL_THEME && cfg.themes.some(th => th.id === URL_THEME)) ? URL_THEME : cfg.theme;
  rendreThemes(cfg.themes, themeChoisi);
  appliquerTheme(themeChoisi);
  if (!themeBranche) {
    themeBranche = true;
    $('#theme').addEventListener('change', () => {
      const id = $('#theme input:checked')?.value;
      if (!id) return;
      appliquerTheme(id);
      garderPreference('theme', { id });
    });
  }
  majPucesFavoris();
  majBarrePorteeReglages(cfg);
  construireFormulaire(cfg.champs);
  afficherServeursMcp();
  afficherServeursLsp();
  afficherTachesHote();
  if (cfg.update) majAffichageUpdate(cfg.update);
  appliquerTextes();
  majBarrePorteeReglages(cfg);
  afficherServeursMcp();
  afficherServeursLsp();
  filtrerReglages();
  restaurerScrollPanneau(scrollSnap);
}
(async () => {
  try {
    appliquerPrefsUI();
    majDispositionStudio();
    ouvrirOnglet(URL_TAB || ongletActuel || 'lancer', false);
    const setDensite = compact => {
      if (densiteCompacte === compact) return;
      densiteCompacte = compact;
      localStorage.setItem('densite', densiteCompacte ? 'compact' : 'comfort');
      appliquerPrefsUI();
      garderPreference('prefs', { density: densiteCompacte ? 'compact' : 'comfort' });
    };
    $('#btn-densite-confort')?.addEventListener('click', () => setDensite(false));
    $('#btn-densite-compact')?.addEventListener('click', () => setDensite(true));
    const COMPACT_CLASSES = ['compact-palette-kbd', 'compact-palette', 'compact-titre', 'compact-funnel', 'compact-tabs', 'compact-proj'];
    let lastTopbarCompactLevel = 0;
    let lastTopbarInline = false;
    let lastTopbarWidth = 0;
    function ajusterModeInstancesBarre() {
      const wrap = $('#instances-barre');
      const inline = $('#instances-inline');
      const droite = $('.barre-droite');
      const barre = $('.barre');
      const onglets = $('.onglets');
      const agentsPill = $('#barre-agents-pill');
      if (!droite || !barre) return;

      const barreDeborde = (extraMargin = 0) => {
        const margin = 4 + Math.max(0, extraMargin);
        if (barre.scrollWidth > barre.clientWidth + 1) return true;
        if (droite.scrollWidth > droite.clientWidth + 1) return true;
        const bRect = barre.getBoundingClientRect();
        const dRect = droite.getBoundingClientRect();
        if (dRect.right > bRect.right - 2) return true;
        if (onglets) {
          const oRect = onglets.getBoundingClientRect();
          if (oRect.right > dRect.left - 2) return true;
        }
        const style = getComputedStyle(droite);
        const gap = parseFloat(style.columnGap || style.gap) || 0;
        let visibleCount = 0;
        let needed = 0;
        for (const ch of droite.children) {
          if (ch.hidden || ch.classList.contains('sr-only')) continue;
          const cs = getComputedStyle(ch);
          if (cs.display === 'none') continue;
          const r = ch.getBoundingClientRect();
          if (r.width <= 0 && r.height <= 0) continue;
          if (r.left < dRect.left - 1 || r.right > bRect.right - 2) return true;
          needed += r.width;
          visibleCount++;
        }
        if (visibleCount > 1) needed += gap * (visibleCount - 1);
        return needed > droite.clientWidth - margin;
      };

      const applyLevel = (lvl, useInline) => {
        for (let i = 0; i < COMPACT_CLASSES.length; i++) {
          barre.classList.toggle(COMPACT_CLASSES[i], i < lvl);
        }
        if (wrap) wrap.classList.toggle('mode-inline', Boolean(useInline));
      };

      const curWidth = barre.clientWidth;
      const widthGrew = lastTopbarWidth > 0 && curWidth - lastTopbarWidth >= 16;
      const widthChanged = Math.abs(curWidth - lastTopbarWidth) >= 2;
      // Reserve hysteresis when un-compacting so transient pills (#barre-agents-pill) never make topbar buttons bounce back and forth.
      const agentsHiddenPad = agentsPill && agentsPill.hidden ? 52 : 0;
      const uncompactMargin = widthGrew ? 8 : (24 + agentsHiddenPad);
      const canTryInline = Boolean(wrap && !wrap.hidden && inline && inline.children.length > 0);

      // Fast stable path: if window width didn't change and current layout does not overflow, keep current compaction level frozen.
      if (!widthChanged && lastTopbarWidth > 0 && !barreDeborde(0)) {
        if (!canTryInline && lastTopbarInline && wrap) {
          wrap.classList.remove('mode-inline');
          lastTopbarInline = false;
        }
        return;
      }

      if (canTryInline) {
        applyLevel(0, true);
        const inlineMargin = lastTopbarInline ? 0 : uncompactMargin;
        if (!barreDeborde(inlineMargin)) {
          lastTopbarCompactLevel = 0;
          lastTopbarInline = true;
          lastTopbarWidth = curWidth;
          const pop = $('#instances-menu-pop');
          if (pop && !pop.hidden) {
            pop.hidden = true;
            $('#btn-instances-menu')?.setAttribute('aria-expanded', 'false');
          }
          return;
        }
      }

      // Compute minimum compact level strictly monotonically; require hysteresis margin before stepping DOWN from lastTopbarCompactLevel.
      let nextLevel = 0;
      applyLevel(0, false);
      while (nextLevel < COMPACT_CLASSES.length && barreDeborde(nextLevel < lastTopbarCompactLevel ? uncompactMargin : 0)) {
        nextLevel += 1;
        applyLevel(nextLevel, false);
      }
      lastTopbarCompactLevel = nextLevel;
      lastTopbarInline = false;
      lastTopbarWidth = curWidth;
    }
    window.ajusterModeInstancesBarre = ajusterModeInstancesBarre;
    if (typeof ResizeObserver !== 'undefined') {
      const barreEl = $('.barre');
      if (barreEl) {
        let roRaf = 0;
        new ResizeObserver(() => {
          if (roRaf) cancelAnimationFrame(roRaf);
          roRaf = requestAnimationFrame(ajusterModeInstancesBarre);
        }).observe(barreEl);
      }
    }
    addEventListener('resize', () => requestAnimationFrame(ajusterModeInstancesBarre));
    requestAnimationFrame(ajusterModeInstancesBarre);
    $('#btn-instances-menu')?.addEventListener('click', ev => {
      ev.stopPropagation();
      const pop = $('#instances-menu-pop');
      if (!pop) return;
      const open = !pop.hidden;
      fermerTousMenus('instances');
      pop.hidden = open;
      $('#btn-instances-menu').setAttribute('aria-expanded', String(!open));
      if (!open) positionnerPopover(pop);
    });
    $('#studio-seance-btn')?.addEventListener('click', ev => {
      ev.stopPropagation();
      const drawer = $('#studio-seance-drawer');
      ouvrirSeanceTiroir(drawer ? drawer.hidden : true);
    });
    $('#studio-seance-fermer')?.addEventListener('click', () => ouvrirSeanceTiroir(false));
    $('#studio-seance-backdrop')?.addEventListener('click', () => ouvrirSeanceTiroir(false));
    let activiteVue = localStorage.getItem('studio_act_vue') === 'appels' ? 'appels' : 'fil';
    function setActiviteVue(vue, memoriser = true) {
      activiteVue = vue === 'appels' ? 'appels' : 'fil';
      if (memoriser) localStorage.setItem('studio_act_vue', activiteVue);
      $('#activite-vue-fil')?.setAttribute('aria-pressed', String(activiteVue === 'fil'));
      $('#activite-vue-appels')?.setAttribute('aria-pressed', String(activiteVue === 'appels'));
      if ($('#fil-liste')) $('#fil-liste').hidden = activiteVue !== 'fil';
      if ($('#bloc-seance-appels')) $('#bloc-seance-appels').hidden = activiteVue !== 'appels';
    }
    window.setActiviteVue = setActiviteVue;
    $('#activite-vue-fil')?.addEventListener('click', () => setActiviteVue('fil'));
    $('#activite-vue-appels')?.addEventListener('click', () => setActiviteVue('appels'));
    setActiviteVue(activiteVue, false);
    document.addEventListener('click', ev => {
      if (!ev.target.closest('.perm-more-wrap')) fermerMenusCartes();
      if (!ev.target.closest('#proj-rules-wrap') && $('#proj-regles-pop') && !$('#proj-regles-pop').hidden) {
        $('#proj-regles-pop').hidden = true;
        $('#btn-proj-regles')?.setAttribute('aria-expanded', 'false');
      }
    });
    $('#studio-reset-panes')?.addEventListener('click', () => {
      confirmerAction(t('ui.confirm.reset_panes'), () => {
        localStorage.removeItem('studio_arbre_w');
        localStorage.removeItem('studio_fil_w');
        localStorage.removeItem('studio_term_h');
        const sh = $('#studio-shell');
        if (sh) {
          sh.style.removeProperty('--arbre-w');
          sh.style.removeProperty('--fil-w');
          sh.style.removeProperty('--term-h');
        }
        voirArbre = true; voirTerminal = true; voirFil = true;
        carteFermeeManuellement = false;
        syncToggleMinimap();
        for (const st of multiStates.values()) st.panes = { tree: null, term: null, insp: null };
        localStorage.setItem('studio_arbre', '1');
        localStorage.setItem('studio_terminal', '1');
        localStorage.setItem('studio_fil', '1');
        majDispositionStudio();
        sauverPrefs({ treeWidth: null, inspectorWidth: null, terminalHeight: null, showTree: true, showTerminal: true, showInspector: true });
        if ($('#studio-menu-pop')) $('#studio-menu-pop').hidden = true;
        $('#studio-menu-btn')?.setAttribute('aria-expanded', 'false');
      });
    });
    $('#studio-vue-solo')?.addEventListener('click', () => basculerVueMulti(false));
    $('#studio-vue-multi')?.addEventListener('click', () => basculerVueMulti(true));
    for (const b of document.querySelectorAll('[data-multi-layout]')) {
      b.addEventListener('click', () => {
        const next = b.dataset.multiLayout;
        vueMultiLayout = ['grid', 'cols', 'rows'].includes(next) ? next : 'grid';
        localStorage.setItem('studio_multi_layout', vueMultiLayout);
        sauverPrefs({ studioMultiLayout: vueMultiLayout });
        majVueMultiUI(false);
      });
    }
    for (const b of document.querySelectorAll('[data-multi-cols]')) {
      b.addEventListener('click', () => {
        const next = b.dataset.multiCols;
        vueMultiCols = ['auto', '1', '2', '3', '4'].includes(next) ? next : 'auto';
        sauverLayoutMulti();
        majVueMultiUI(false);
        appliquerGeometrieMulti(true);
      });
    }
    $('#studio-multi-reset')?.addEventListener('click', () => confirmerAction(t('ui.confirm.reset_multi'), reinitialiserLayoutMulti));
    $('#studio-multi-actifs')?.addEventListener('click', () => {
      vueMultiActifsSeulement = !vueMultiActifsSeulement;
      localStorage.setItem('studio_multi_actifs', vueMultiActifsSeulement ? '1' : '0');
      sauverPrefs({ studioMultiActiveOnly: vueMultiActifsSeulement });
      majVueMultiUI(false);
      rendreGrilleMulti(false);
    });
    $('#studio-multi-filter')?.addEventListener('input', ev => {
      multiFilterQuery = (ev.currentTarget.value || '').trim();
      rendreGrilleMulti(false);
    });
    $('#kpi-copier-lien')?.addEventListener('click', ev => {
      const btn = ev.currentTarget;
      const targetPort = portCibleSeance();
      const m = obtenirMcpSeance();
      const url = (m && m.lien) ? String(m.lien) : (btn.dataset.copyUrl || '');
      const folderName = nomDossier((m && m.dossier) || '');
      // Within the click itself: a browser refuses a copy that comes after a slow answer.
      if (url && navigator.clipboard && navigator.clipboard.writeText) navigator.clipboard.writeText(url).catch(() => {});
      avecChargement(btn, async () => {
        const r = await api('action', { nom: 'lien', port: targetPort }).catch(e => ({ ok: false, message: e.message }));
        if (r.ok) animerCopie(btn);
        toast(r.ok ? t('ui.session.link_copied_proj', { folder: folderName }) : r.message, !r.ok);
      });
    });
    $('#kpi-copier-tous-liens')?.addEventListener('click', async ev => {
      const btn = ev.currentTarget;
      const lines = [];
      for (const inst of ordreVisiblesMulti(instancesConnues)) {
        const st = multiStates.get(inst.port);
        const sm = (st && st.mcp) || (dernierMcp && dernierMcp.port === inst.port ? dernierMcp : null);
        const ok = sm && (sm.lienValide !== undefined ? !!sm.lienValide : !!sm.lien) && !!sm.lien;
        if (ok) lines.push(`${nomDossier(inst.dossier)}: ${sm.lien}`);
      }
      if (!lines.length) { toast(t('ui.link.not_ready'), true); return; }
      try {
        await navigator.clipboard.writeText(lines.join('\n'));
        animerCopie(btn);
        toast(t('ui.session.all_links_copied', { count: lines.length }));
      } catch {
        toast(t('ui.studio.copy_failed'), true);
      }
    });
    const onReducedMotionChange = ev => {
      animationsReduites = !!ev.currentTarget.checked;
      localStorage.setItem('reduced_motion', animationsReduites ? '1' : '0');
      appliquerPrefsUI();
      sauverPrefs({ reducedMotion: animationsReduites });
    };
    $('#ed-reduced-motion')?.addEventListener('change', onReducedMotionChange);
    $('#set-reduced-motion')?.addEventListener('change', onReducedMotionChange);
    const onNotifSoundChange = ev => {
      notifsActives = !!ev.currentTarget.checked;
      localStorage.setItem('notif_sound', notifsActives ? '1' : '0');
      appliquerPrefsUI();
      sauverPrefs({ notifSound: notifsActives });
      if (notifsActives) {
        jouerCarillon('access');
        if (!NATIVE_MODE && typeof Notification !== 'undefined' && Notification.permission === 'default') {
          Notification.requestPermission().catch(() => {});
        }
      }
    };
    $('#ed-notif-sound')?.addEventListener('change', onNotifSoundChange);
    $('#set-notif-sound')?.addEventListener('change', onNotifSoundChange);
    const onNotifAskChange = ev => {
      notifAgentAsk = !!ev.currentTarget.checked;
      localStorage.setItem('notif_agent_ask', notifAgentAsk ? '1' : '0');
      appliquerPrefsUI();
      sauverPrefs({ notifOnAgentAsk: notifAgentAsk });
      if (notifAgentAsk && notifsActives) {
        jouerCarillon('access');
      }
    };
    $('#ed-notif-ask')?.addEventListener('change', onNotifAskChange);
    $('#set-notif-ask')?.addEventListener('change', onNotifAskChange);
    const onConfirmDestructiveChange = ev => {
      confirmDestructive = !!ev.currentTarget.checked;
      localStorage.setItem('confirm_destructive', confirmDestructive ? '1' : '0');
      appliquerPrefsUI();
      sauverPrefs({ confirmDestructive });
    };
    $('#ed-confirm-destructive')?.addEventListener('change', onConfirmDestructiveChange);
    $('#set-confirm-destructive')?.addEventListener('change', onConfirmDestructiveChange);
    $('#btn-test-notif')?.addEventListener('click', ev => {
      if (!notifsActives) {
        toast(t('ui.settings.notif_test_disabled'), true);
        return;
      }
      avecChargement(ev.currentTarget, async () => {
        jouerCarillon('access');
        const title = t('ui.settings.notif_test_title');
        const body = t('ui.settings.notif_test_body');
        if (!readOnlyAuthMode) {
          const r = await api('notify', { title, body, critical: false, force: true }).catch(e => ({ ok: false, message: e.message }));
          if (r && r.ok === false) { toast(r.message || r.error || t('ui.err.request_failed'), true); return; }
        }
        if (!NATIVE_MODE && typeof Notification !== 'undefined') {
          if (Notification.permission === 'granted') {
            try { new Notification(title, { body, tag: 'rebound-test-notif' }); } catch {}
          } else if (Notification.permission === 'default') {
            Notification.requestPermission().then(p => {
              if (p === 'granted') { try { new Notification(title, { body, tag: 'rebound-test-notif' }); } catch {} }
            }).catch(() => {});
          }
        }
        toast(t('ui.settings.notif_test_sent'));
      });
    });
    const onIdleAlertMinChange = ev => {
      const raw = parseInt(ev.currentTarget.value, 10);
      agentIdleAlertMin = Number.isFinite(raw) ? Math.max(0, Math.min(120, raw)) : DEFAULT_AGENT_IDLE_ALERT_MIN;
      localStorage.setItem('agent_idle_alert_min', String(agentIdleAlertMin));
      appliquerPrefsUI();
      sauverPrefs({ agentIdleAlertMin });
      if ($('#bandeau-bloque')) $('#bandeau-bloque').dataset.sig = '';
      if (dernierMcp) evaluerAlertesBlocage(dernierMcp);
      if (typeof majStatutLive === 'function' && dernierMcp && !vueMultiActive) {
        const idsNow = [...new Set([...(dernierMcp.enCours || []).map(a => a.sessionId).filter(Boolean)])];
        majStatutLive(idsNow.length > 0 || (dernierMcp.enCours || []).length > 0, idsNow);
      }
    };
    $('#ed-idle-alert-min')?.addEventListener('change', onIdleAlertMinChange);
    $('#set-idle-alert-min')?.addEventListener('change', onIdleAlertMinChange);
    $('#kpi-ouvrir-dos')?.addEventListener('click', ev => {
      const m = obtenirMcpSeance();
      const dos = m && m.dossier;
      if (!dos) return;
      avecChargement(ev.currentTarget, async () => {
        const r = await api('action', { nom: 'ouvrir-dossier', dossier: dos }).catch(e => ({ ok: false, message: e.message }));
        toast(r.message, !r.ok);
      });
    });
    const basculerTousGroupes = open => {
      for (const d of document.querySelectorAll('[data-panneau="reglages"] details.groupe-reglages:not([hidden])')) d.open = open;
    };
    $('#btn-reglages-deplier')?.addEventListener('click', () => basculerTousGroupes(true));
    $('#btn-reglages-replier')?.addEventListener('click', () => basculerTousGroupes(false));
    for (const btn of document.querySelectorAll('#reglages-nav .reglages-nav-btn[data-reg-cat]')) {
      btn.addEventListener('click', () => selectSettingsCategory(btn.dataset.regCat, { clearSearch: true }));
    }
    $('#btn-clear-reglages-search')?.addEventListener('click', () => {
      if ($('#filtre-reglages')) $('#filtre-reglages').value = '';
      if (filtreModifiesSeulement) {
        filtreModifiesSeulement = false;
        if ($('#cb-filtre-modifies')) $('#cb-filtre-modifies').checked = false;
      }
      filtrerReglages();
    });
    $('#btn-reglages-show-all')?.addEventListener('click', () => setSettingsView('all'));
    for (const id of ['#tache-nom', '#tache-prog', '#tache-args']) {
      $(id)?.addEventListener('keydown', e => { if (e.key === 'Enter') { e.preventDefault(); $('#btn-ajouter-tache')?.click(); } });
    }
    $('#btn-raccourcis')?.addEventListener('click', () => { if ($('#modal-raccourcis')) $('#modal-raccourcis').hidden = false; });
    $('#raccourcis-fermer')?.addEventListener('click', () => { if ($('#modal-raccourcis')) $('#modal-raccourcis').hidden = true; });
    $('#modal-raccourcis')?.addEventListener('click', ev => { if (ev.target === $('#modal-raccourcis')) $('#modal-raccourcis').hidden = true; });
    $('#btn-nav-guide')?.addEventListener('click', () => ouvrirGuide(true));

    // Settings Essential / All view toggle
    const setSettingsView = next => {
      if (next !== 'essential' && next !== 'all') return;
      settingsView = next;
      localStorage.setItem('settings_view', settingsView);
      sauverPrefs({ settingsView });
      filtrerReglages();
    };
    $('#btn-reglages-essentiel')?.addEventListener('click', () => setSettingsView('essential'));
    $('#btn-reglages-tous')?.addEventListener('click', () => setSettingsView('all'));

    // Setup Guide & No-Docker fallback modal controls
    $('#btn-guide')?.addEventListener('click', () => ouvrirGuide(true));
    $('#btn-relancer-guide')?.addEventListener('click', () => ouvrirGuide(true));
    $('#btn-nodocker-guide')?.addEventListener('click', () => ouvrirGuide(true));
    $('#guide-fermer')?.addEventListener('click', () => fermerGuide(true));
    $('#guide-skip')?.addEventListener('click', () => fermerGuide(true));
    $('#modal-guide')?.addEventListener('click', ev => { if (ev.target === $('#modal-guide')) fermerGuide(true); });
    $('#guide-prev')?.addEventListener('click', () => afficherEtapeGuide(guideStep - 1));
    $('#guide-next')?.addEventListener('click', async () => {
      if (guideStep === 0) {
        const ddOk = await syncGuideDataDirIfPending();
        if (!ddOk) return;
      }
      afficherEtapeGuide(guideStep + 1);
    });
    $('#guide-rescan')?.addEventListener('click', ev => avecChargement(ev.currentTarget, () => chargerEnv(true)));
    for (const b of document.querySelectorAll('[data-guide-step]')) {
      b.addEventListener('click', () => afficherEtapeGuide(Number(b.dataset.guideStep)));
    }
    for (const b of document.querySelectorAll('[data-guide-lang]')) {
      b.addEventListener('click', async () => {
        const next = b.dataset.guideLang;
        if (!next || next === langue) return;
        langue = next; localStorage.setItem('langue', langue); appliquerTextes();
        try { await garderPreference('langue', { langue }); await Promise.all([chargerConfig(), sonder()]); } catch {}
        rendreDiagnosticMoteurs('#guide-env-grid', true);
        majRecoGuide();
        majSelectionGuideUI();
      });
    }
    for (const c of document.querySelectorAll('[data-guide-mode]')) {
      c.addEventListener('click', () => {
        guideSelectedMode = c.dataset.guideMode;
        majSelectionGuideUI();
      });
    }
    $('#guide-container-engine')?.addEventListener('change', ev => {
      guideContainerEngine = ev.currentTarget.value;
      majSelectionGuideUI();
    });
    $('#guide-btn-setup-wsl')?.addEventListener('click', ev => installerWslDepuisUi(ev.currentTarget));
    for (const c of document.querySelectorAll('[data-guide-tunnel]')) {
      c.addEventListener('click', () => {
        guideSelectedTunnel = c.dataset.guideTunnel;
        majSelectionGuideUI();
      });
    }
    $('#guide-trust-mode')?.addEventListener('change', ev => {
      guideSelectedTrust = ev.currentTarget.value;
    });
    $('#guide-parcourir')?.addEventListener('click', ev => parcourirVers(ev.currentTarget, $('#guide-dos'), 'dossier'));
    $('#guide-datadir-browse')?.addEventListener('click', async ev => {
      const btn = ev.currentTarget;
      const inp = $('#guide-datadir-inp');
      const prev = inp ? inp.value : '';
      await parcourirVers(btn, inp, 'dossier');
      const next = (inp?.value || '').trim();
      if (next && next !== prev) {
        await appliquerDataDir(next, false, true, $('#guide-datadir-apply'));
      }
    });
    $('#guide-datadir-apply')?.addEventListener('click', ev => appliquerDataDir(($('#guide-datadir-inp')?.value || '').trim(), false, true, ev.currentTarget));
    $('#datadir-browse')?.addEventListener('click', ev => parcourirVers(ev.currentTarget, $('#datadir-inp'), 'dossier'));
    $('#datadir-apply')?.addEventListener('click', ev => {
      const btn = ev.currentTarget;
      const target = ($('#datadir-inp')?.value || '').trim();
      const mig = Boolean($('#datadir-migrate')?.checked);
      confirmerAction(t('ui.confirm.datadir_apply', { path: target || '-' }), () => appliquerDataDir(target, false, mig, btn));
    });
    $('#datadir-reset')?.addEventListener('click', ev => {
      const btn = ev.currentTarget;
      const mig = Boolean($('#datadir-migrate')?.checked);
      confirmerAction(t('ui.confirm.datadir_reset'), () => appliquerDataDir('', true, mig, btn));
    });
    $('#datadir-open')?.addEventListener('click', () => api('data-dir', { open: true }).catch(() => {}));
    $('#btn-factory-reset-open')?.addEventListener('click', ouvrirModalFactoryReset);
    $('#fr-fermer')?.addEventListener('click', fermerModalFactoryReset);
    $('#fr-annuler')?.addEventListener('click', fermerModalFactoryReset);
    $('#modal-factory-reset')?.addEventListener('click', ev => { if (ev.target === $('#modal-factory-reset')) fermerModalFactoryReset(); });
    $('#fr-next-btn')?.addEventListener('click', () => {
      if (factoryResetStep === 1) {
        factoryResetStep = 2;
        majModalFactoryReset();
        return;
      }
      if (factoryResetStep === 2) {
        if (!$('#fr-check-s2')?.checked) {
          const errEl = $('#fr-err-txt');
          if (errEl) { errEl.textContent = t('ui.factory.err_check'); errEl.hidden = false; }
          return;
        }
        factoryResetStep = 3;
        majModalFactoryReset();
        $('#fr-keyword-inp')?.focus();
      }
    });
    $('#fr-keyword-inp')?.addEventListener('input', () => {
      const execBtn = $('#fr-exec-btn');
      if (execBtn) {
        const val = String($('#fr-keyword-inp')?.value || '').trim().toUpperCase();
        execBtn.disabled = !FACTORY_WORDS.has(val);
      }
    });
    $('#fr-exec-btn')?.addEventListener('click', ev => executerFactoryReset(ev.currentTarget));
    $('#carte-dossier-config')?.addEventListener('toggle', ev => { if (ev.currentTarget.open) chargerDataDirUI(); });
    $('#carte-debug')?.addEventListener('toggle', ev => { if (ev.currentTarget.open) chargerDebugUI(); });
    // Paints the state the server confirmed; says the error and returns null otherwise.
    const actionDebug = async corps => {
      const r = await api('debug', corps).catch(e => ({ ok: false, error: e.message }));
      if (r.status) peindreDebug(r.status);
      if (r.ok !== false) return r;
      toast(r.error || r.message || t('ui.err.request_failed'), true);
      return null;
    };
    $('#debug-toggle')?.addEventListener('change', async ev => {
      const c = ev.currentTarget, enabled = Boolean(c.checked);
      const r = await actionDebug({ action: 'toggle', enabled });
      if (!r) c.checked = !enabled;
    });
    $('#debug-level')?.addEventListener('change', () => chargerDebugUI());
    $('#debug-refresh')?.addEventListener('click', () => chargerDebugUI());
    $('#debug-open')?.addEventListener('click', () => actionDebug({ action: 'open' }));
    $('#debug-clear')?.addEventListener('click', () => {
      confirmerAction(t('ui.confirm.clear_debug'), async () => {
        if (await actionDebug({ action: 'clear' })) toast(t('ui.debug.cleared'));
      });
    });
    $('#debug-copy')?.addEventListener('click', async ev => {
      await chargerDebugUI();
      const st = dernierDebugStatus || {};
      const lines = (st.entries && st.entries.length)
        ? st.entries.map(e => `[${e.ts}] [${e.level}] [${e.scope}] ${e.message}`)
        : (st.tail || []);
      const report = [
        `rebound-mcp v${st.version || '?'} (${st.os || '?'}/${st.arch || '?'})`,
        `dataDir: ${st.dataDir || '?'}`,
        `debug: ${st.enabled ? 'ON' : 'OFF'}`,
        '---',
        ...(lines.length ? lines : ['(empty)']),
      ].join('\n');
      try {
        await navigator.clipboard.writeText(report);
        animerCopie(ev.currentTarget);
        toast(t('ui.debug.copied'));
      } catch {
        toast(t('ui.studio.copy_failed'), true);
      }
    });
    chargerDataDirUI().catch(() => {});
    chargerDebugUI().catch(() => {});
    $('#guide-start-folder')?.addEventListener('click', ev => appliquerChoixGuide(true, ev.currentTarget));
    $('#guide-done-only')?.addEventListener('click', ev => appliquerChoixGuide(false, ev.currentTarget));
    $('#guide-btn-check-ts')?.addEventListener('click', ev => verifierTunnelDepuisGuide(ev.currentTarget));
    $('#guide-btn-shortcut')?.addEventListener('click', ev => creerRaccourciBureau(ev.currentTarget));
    $('#btn-creer-raccourci')?.addEventListener('click', ev => creerRaccourciBureau(ev.currentTarget));

    $('#nobox-fermer')?.addEventListener('click', () => { if ($('#modal-sans-bac')) $('#modal-sans-bac').hidden = true; });
    $('#modal-sans-bac')?.addEventListener('click', ev => { if (ev.target === $('#modal-sans-bac')) $('#modal-sans-bac').hidden = true; });
    $('#nobox-direct')?.addEventListener('click', async ev => {
      if (!noboxCtx) return;
      const ctx = noboxCtx;
      if ($('#modal-sans-bac')) $('#modal-sans-bac').hidden = true;
      await avecChargement(ev.currentTarget, async () => {
        const payload = ctx.permId ? { nom: 'demarrer-permanente', id: ctx.permId } : { nom: 'simple', dossier: ctx.dossier };
        const r = await api('action', payload).catch(e => ({ ok: false, message: e.message }));
        toast(r.message, !r.ok);
        await sonder();
      });
    });
    $('#nobox-alt')?.addEventListener('click', async ev => {
      if (!noboxCtx || !noboxCtx.alt) return;
      const ctx = noboxCtx;
      if ($('#modal-sans-bac')) $('#modal-sans-bac').hidden = true;
      await avecChargement(ev.currentTarget, async () => {
        const sr = await api('reglages', { 'bac:moteur': ctx.alt, _project: ctx.dossier }).catch(e => ({ ok: false, erreurs: [e.message] }));
        if (!sr.ok) { toast((sr.erreurs || [sr.message]).join(' — '), true); return; }
        await chargerConfig();
        await lancerBacDirectement(ctx.dossier, ctx.btn, ctx.cardKey, ctx.setCardTransition);
      });
    });
    $('#nobox-guide')?.addEventListener('click', () => {
      if ($('#modal-sans-bac')) $('#modal-sans-bac').hidden = true;
      ouvrirGuide(true);
    });
    $('#nobox-anyway')?.addEventListener('click', async () => {
      if (!noboxCtx) return;
      const ctx = noboxCtx;
      if ($('#modal-sans-bac')) $('#modal-sans-bac').hidden = true;
      await lancerBacDirectement(ctx.dossier, ctx.btn, ctx.cardKey, ctx.setCardTransition);
    });
    $('#brand-version')?.addEventListener('click', basculerMenuUpdateTopbar);
    $('#btn-pop-upd-install')?.addEventListener('click', ev => installerMiseAJour(ev.currentTarget, { stayOnTab: true }));
    $('#btn-pop-upd-stage')?.addEventListener('click', ev => preTelechargerMiseAJour(ev.currentTarget));
    $('#btn-pop-upd-check')?.addEventListener('click', ev => verifierMiseAJour(ev.currentTarget));
    $('#btn-pop-upd-rollback')?.addEventListener('click', ev => rollbackMiseAJour(ev.currentTarget));
    $('#btn-pop-upd-settings')?.addEventListener('click', ouvrirSectionMisesAJour);
    document.addEventListener('click', ev => {
      const wrap = $('#brand-upd-wrap');
      if (wrap && !wrap.contains(ev.target)) fermerMenuUpdateTopbar();
    });
    document.addEventListener('keydown', ev => {
      if (ev.key === 'Escape') fermerMenuUpdateTopbar();
      if ((ev.ctrlKey || ev.metaKey) && (ev.key === 's' || ev.key === 'S')) {
        if (ongletActuel === 'studio' && estModeIdeActif() && fichierAffiche && !$('#ide-editor-wrap')?.hidden) {
          ev.preventDefault();
          sauverFichierIde(false);
        }
      }
    });

    // ---- Studio IDE Mode (Solo only, OFF by default in Display menu) ----
    const IDE_HIGHLIGHT_MAX_LINES = 3000;

    function majBarreStatutIde() {
      const ta = $('#ide-textarea');
      const stEl = $('#ide-status-state');
      const posEl = $('#ide-status-pos');
      const langEl = $('#ide-status-lang');
      const saveBtn = $('#ide-save-btn');
      const revBtn = $('#ide-revert-btn');
      const path = fichierAffiche ? fichierAffiche.chemin : '';
      const draft = path ? ideDrafts.get(path) : null;
      const dirty = !!(draft && draft.dirty);
      if (stEl) {
        stEl.classList.toggle('dirty', dirty);
        stEl.textContent = ideSaving
          ? t('ui.studio.ide_status_saving')
          : (dirty ? t('ui.studio.ide_status_dirty') : t('ui.studio.ide_status_saved'));
      }
      if (saveBtn) {
        saveBtn.classList.toggle('dirty', dirty);
        saveBtn.disabled = !dirty || ideSaving;
      }
      if (revBtn) revBtn.hidden = !estModeIdeActif() || !dirty;
      if (ta && posEl) {
        const before = ta.value.slice(0, ta.selectionStart || 0);
        const lines = before.split('\n');
        const line = lines.length;
        const col = lines[lines.length - 1].length + 1;
        posEl.textContent = t('ui.studio.ide_status_pos', { line, col });
      }
      if (langEl) {
        const ext = path.includes('.') ? path.split('.').pop().toLowerCase() : 'text';
        langEl.textContent = ext;
      }
    }

    function rendreSurfaceIde(text, chemin) {
      const wrap = $('#ide-editor-wrap');
      const pre = $('#ide-highlight');
      const gut = $('#ide-gutter');
      if (!wrap || !pre || !gut) return;
      const lines = text.split('\n');
      const count = Math.max(1, lines.length);
      let nums = '';
      for (let i = 1; i <= count; i++) nums += i + '\n';
      gut.textContent = nums;
      const usePlain = count > IDE_HIGHLIGHT_MAX_LINES;
      wrap.classList.toggle('plain', usePlain);
      if (!usePlain) {
        const ext = (chemin || '').includes('.') ? chemin.split('.').pop().toLowerCase() : '';
        const htmlLines = lines.map(l => surligner(l, ext));
        pre.innerHTML = htmlLines.join('\n') + '\n';
      } else {
        pre.textContent = '';
      }
    }

    function syncScrollIde() {
      const ta = $('#ide-textarea');
      const pre = $('#ide-highlight');
      const gut = $('#ide-gutter');
      if (!ta) return;
      if (pre) { pre.scrollTop = ta.scrollTop; pre.scrollLeft = ta.scrollLeft; }
      if (gut) { gut.scrollTop = ta.scrollTop; }
    }

    majModeIdeUI = function _majModeIdeUI() {
      const actif = estModeIdeActif();
      const cb = $('#toggle-ide-mode');
      const row = $('#pop-row-ide-mode');
      if (cb) {
        cb.checked = !vueMultiActive && !!studioIdePref;
        cb.disabled = readOnlyAuthMode || EMBED_MODE;
      }
      if (row) {
        row.classList.toggle('desactive', readOnlyAuthMode || EMBED_MODE);
        row.title = vueMultiActive ? t('ui.studio.ide_from_multi', { folder: nomDossier((obtenirMcpSeance() || {}).dossier || '') }) : t('ui.studio.ide_mode_title');
      }
      $('#zone-studio')?.classList.toggle('ide-actif', actif);
      const wrap = $('#ide-editor-wrap');
      if (wrap) {
        wrap.classList.toggle('wrap', wrapEditeur);
        wrap.style.setProperty('--ed-font', taillePoliceEd + 'px');
      }
      const canFileOp = actif && Boolean(fichierAffiche && fichierAffiche.chemin && fichierAffiche.existe && !fichierAffiche.chemin.startsWith('@'));
      if ($('#ide-new-file')) $('#ide-new-file').hidden = !actif;
      if ($('#ide-rename-file')) { $('#ide-rename-file').hidden = !actif; $('#ide-rename-file').disabled = !canFileOp; }
      if ($('#ide-delete-file')) { $('#ide-delete-file').hidden = !actif; $('#ide-delete-file').disabled = !canFileOp; }
      const inDiffReadonly = actif && fichierAffiche && fichierAffiche.existe && modeEditeur === 'diff' && fichierAffiche.etat !== 'r';
      if ($('#ide-switch-edit')) $('#ide-switch-edit').hidden = !inDiffReadonly;
      if ($('#ide-save-btn')) $('#ide-save-btn').hidden = !actif || !fichierAffiche || !fichierAffiche.existe || inDiffReadonly;
      if ($('#ide-term-bar')) $('#ide-term-bar').hidden = !actif;
      if (!actif) {
        if (wrap) wrap.hidden = true;
        if ($('#ide-conflict-bar')) $('#ide-conflict-bar').hidden = true;
        if ($('#editeur')) $('#editeur').hidden = false;
      }
      majBarreStatutIde();
    }

    syncIdePourFichier = async function _syncIdePourFichier(e, animer) {
      const wrap = $('#ide-editor-wrap');
      const ed = $('#editeur');
      const ta = $('#ide-textarea');
      const conflictBar = $('#ide-conflict-bar');
      if (!wrap || !ed || !ta) return false;
      const editableView = estModeIdeActif()
        && !animer
        && e
        && e.existe
        && !String(e.chemin || '').startsWith('@')
        && (modeEditeur === 'code' || e.etat === 'r');
      if (!editableView) {
        wrap.hidden = true;
        ed.hidden = false;
        if (conflictBar) conflictBar.hidden = true;
        majModeIdeUI();
        return false;
      }
      let draft = ideDrafts.get(e.chemin);
      if (!draft) {
        const r = await api('scene-file' + mcpQuery(`path=${encodeURIComponent(e.chemin)}&raw=1`)).catch(() => null);
        if (fichierAffiche !== e) return true;
        draft = ideDrafts.get(e.chemin);   // loaded twice: the first answer may already hold what was typed since
        if (!draft && (!r || !r.ok || typeof r.texte !== 'string')) {
          wrap.hidden = true;
          ed.hidden = false;
          toast(t('ui.studio.ide_too_large'), true);
          majModeIdeUI();
          return false;
        }
        if (!draft) {
          draft = {
            baseText: r.texte,
            baseHash: r.hash || '',
            text: r.texte,
            dirty: false,
            conflict: false,
          };
          ideDrafts.set(e.chemin, draft);
        }
      }
      ed.hidden = true;
      wrap.hidden = false;
      $('#reperes').replaceChildren();
      $('#ed-copier').disabled = false;
      if (ta.value !== draft.text) ta.value = draft.text;
      ta.dataset.chemin = e.chemin;   // the file this text belongs to, even while the next tab is loading
      rendreSurfaceIde(draft.text, e.chemin);
      syncScrollIde();
      if (conflictBar) conflictBar.hidden = !draft.conflict;
      majModeIdeUI();
      return true;
    }

    // The agent changed a file open in the IDE: refresh it if nothing was typed, warn and let the user choose otherwise.
    rechargerBrouillon = async function _rechargerBrouillon(chemin, draft) {
      if (!draft.dirty) {
        const r = await api('scene-file' + mcpQuery(`path=${encodeURIComponent(chemin)}&raw=1`)).catch(() => null);
        if (ideDrafts.get(chemin) !== draft) return;
        if (r && r.ok && typeof r.texte === 'string' && !draft.dirty) {
          draft.baseText = draft.text = r.texte;
          draft.baseHash = r.hash || '';
          draft.conflict = false;
        } else draft.conflict = true;
      } else draft.conflict = true;
      const ta = $('#ide-textarea');
      if (!ta || ta.dataset.chemin !== chemin) return;
      if (ta.value !== draft.text) {
        const curseur = ta.selectionStart;
        ta.value = draft.text;
        ta.selectionStart = ta.selectionEnd = curseur;
        rendreSurfaceIde(draft.text, chemin);
        syncScrollIde();
      }
      if (fichierAffiche && fichierAffiche.chemin === chemin && !$('#ide-editor-wrap').hidden) $('#ide-conflict-bar').hidden = !draft.conflict;
      majBarreStatutIde();
    };

    async function sauverFichierIde(force = false, chemin = fichierAffiche && fichierAffiche.chemin) {
      if (!estModeIdeActif() || !chemin || ideSaving) return;
      const draft = ideDrafts.get(chemin);
      if (!draft) return;
      const content = draft.text, encore = vueGardee();
      const aLecran = () => encore() && fichierAffiche && fichierAffiche.chemin === chemin;
      ideSaving = true;
      majBarreStatutIde();
      try {
        const r = await api('studio-write', {
          port: instancePort,
          path: chemin,
          content,
          expectedHash: force ? '' : (draft.baseHash || ''),
          force: !!force,
        });
        if (r && r.conflict) {
          draft.conflict = true;
          draft.diskText = r.currentText;
          draft.diskHash = r.currentHash || '';
          if (aLecran() && $('#ide-conflict-bar')) $('#ide-conflict-bar').hidden = false;
          return;
        }
        if (!r || !r.ok) {
          toast((r && (r.error || r.message)) || t('ui.err.request_failed'), true);
          return;
        }
        draft.baseText = content;
        draft.baseHash = r.hash || '';
        draft.dirty = draft.text !== content;   // typing went on while the save was in flight
        draft.conflict = false;
        if (aLecran()) {
          if ($('#ide-conflict-bar')) $('#ide-conflict-bar').hidden = true;
          fichierAffiche.apres = content;
          fichierAffiche.lignesHtml = null;
          if (r.changeId) {
            fichierAffiche.changeId = r.changeId;
            const btnUndo = $('#ed-annuler');
            if (btnUndo) { btnUndo.hidden = false; btnUndo.dataset.changeId = String(r.changeId); }
          }
        }
        majOngletsEditeur();
        toast(t('ui.studio.ide_saved', { path: chemin }));
        declencherSondeScene();
      } catch (err) {
        toast(err.message || t('ui.err.request_failed'), true);
      } finally {
        ideSaving = false;
        majBarreStatutIde();
      }
    }

    arreterSuiviJobIde = function _arreterSuiviJobIde() {
      if (ideActiveJob && ideActiveJob.timer) clearInterval(ideActiveJob.timer);
      ideActiveJob = null;
      const promptEl = $('#ide-term-prompt');
      const inputEl = $('#ide-term-input');
      const runBtn = $('#ide-term-run');
      const stopBtn = $('#ide-term-stop');
      if (promptEl) { promptEl.textContent = '$'; promptEl.classList.remove('stdin'); }
      if (inputEl) inputEl.placeholder = t('ui.studio.ide_term_ph');
      if (runBtn) runBtn.textContent = t('ui.studio.ide_term_run');
      if (stopBtn) stopBtn.hidden = true;
    }

    function finaliserBlocJobIde(jobState, data) {
      if (!jobState) return;
      const ok = data && (data.exitCode === 0 || data.status === 'exited' && data.exitCode === 0);
      const code = data && data.exitCode != null ? data.exitCode : null;
      jobState.bloc.classList.remove('en-cours');
      jobState.bloc.dataset.ok = ok ? '1' : '0';
      jobState.invite.classList.toggle('rate', !ok);
      jobState.badge.className = 'term-badge ' + (ok ? 'ok' : 'ko');
      jobState.badge.textContent = ok ? 'OK' : (code != null ? `ERR ${code}` : 'ERR');
      const txt = String((data && data.output) || '').replace(/\s+$/, '');
      jobState.corps.textContent = txt;
      $('#term-dot').className = 'term-dot ' + (ok ? 'ok' : 'ko');
      const term = $('#terminal');
      if (term) term.scrollTop = term.scrollHeight;
      filtrerTerminal();
      arreterSuiviJobIde();
    }

    let ideCmdEnvoi = false;
    async function lancerCommandeIde(rawCmd) {
      const cmd = String(rawCmd || '').trim();
      if (!cmd || !estModeIdeActif() || ideCmdEnvoi) return;   // the text stays in the bar until the first command answers
      const inputEl = $('#ide-term-input');

      // If a human job is still running, send input to its stdin instead of spawning another
      if (ideActiveJob) {
        if (inputEl) inputEl.value = '';
        try {
          const r = await api('studio-exec-stdin', {
            port: instancePort,
            id: ideActiveJob.id,
            input: cmd + '\n',
          });
          if (r && r.ok) {
            ideActiveJob.corps.textContent = String(r.output || '').replace(/\s+$/, '');
            $('#terminal').scrollTop = $('#terminal').scrollHeight;
            if (r.done) finaliserBlocJobIde(ideActiveJob, r);
          } else {
            toast((r && r.error) || t('ui.err.request_failed'), true);
          }
        } catch (err) {
          toast(err.message, true);
        }
        return;
      }

      if (inputEl) inputEl.value = '';
      if (ideCmdHistory[0] !== cmd) {
        ideCmdHistory.unshift(cmd);
        if (ideCmdHistory.length > 60) ideCmdHistory.pop();
        try { sessionStorage.setItem('studio_ide_cmd_hist', JSON.stringify(ideCmdHistory)); } catch {}
      }
      ideCmdHistIdx = -1;

      const term = $('#terminal');
      if (!term) return;
      if (!voirTerminal) $('#toggle-terminal')?.click();
      nbCmds++;
      $('#term-compte').textContent = t('ui.studio.cmd_count', { count: nbCmds });
      $('#stat-cmds').textContent = String(nbCmds);
      $('#term-dot').className = 'term-dot';

      const bloc = Object.assign(document.createElement('div'), { className: 'term-bloc en-cours' });
      const entete = Object.assign(document.createElement('div'), { className: 'term-entete' });
      const youSp = Object.assign(document.createElement('span'), { className: 'term-you-badge', textContent: t('ui.studio.ide_you_badge') });
      const invite = Object.assign(document.createElement('span'), { className: 'invite', textContent: '$ ' + cmd });
      const heure = Object.assign(document.createElement('span'), { className: 'term-heure', textContent: new Date().toLocaleTimeString().slice(0, 8) });
      const badge = Object.assign(document.createElement('span'), { className: 'term-badge', textContent: t('ui.studio.term_badge_running') });
      const corps = Object.assign(document.createElement('div'), { className: 'term-sortie' });
      entete.append(youSp, invite, heure, badge);
      bloc.append(entete, corps);
      term.append(bloc);
      while (term.childElementCount > TERMINAL_MAX) term.firstChild.remove();
      term.scrollTop = term.scrollHeight;

      const encore = vueGardee();
      ideCmdEnvoi = true;
      try {
        const r = await api('studio-exec', { port: instancePort, command: cmd, waitMs: 3500 });
        if (!encore()) return;
        if (!r || !r.ok) {
          finaliserBlocJobIde({ bloc, corps, badge, invite }, { exitCode: 1, output: (r && r.error) || t('ui.err.request_failed') });
          return;
        }
        if (r.jobId) ideRenderedJobIds.add(r.jobId);
        if (r.done) {
          finaliserBlocJobIde({ bloc, corps, badge, invite }, r);
          return;
        }
        // Still running: switch input bar to stdin mode + poll output live
        corps.textContent = String(r.output || '').replace(/\s+$/, '');
        term.scrollTop = term.scrollHeight;
        const jobState = { id: r.jobId, command: cmd, bloc, corps, badge, invite, timer: null };
        ideActiveJob = jobState;
        const promptEl = $('#ide-term-prompt');
        const runBtn = $('#ide-term-run');
        const stopBtn = $('#ide-term-stop');
        if (promptEl) { promptEl.textContent = 'stdin>'; promptEl.classList.add('stdin'); }
        if (inputEl) inputEl.placeholder = t('ui.studio.ide_term_stdin_ph');
        if (runBtn) runBtn.textContent = t('ui.studio.ide_term_send');
        if (stopBtn) stopBtn.hidden = false;
        jobState.timer = setInterval(async () => {
          if (ideActiveJob !== jobState) return;
          try {
            const st = await api('studio-job' + mcpQuery(`id=${encodeURIComponent(jobState.id)}`));
            if (ideActiveJob !== jobState) return;
            if (!st || !st.ok) { arreterSuiviJobIde(); return; }
            jobState.corps.textContent = String(st.output || '').replace(/\s+$/, '');
            term.scrollTop = term.scrollHeight;
            if (st.done) finaliserBlocJobIde(jobState, st);
          } catch {}
        }, 500);
      } catch (err) {
        finaliserBlocJobIde({ bloc, corps, badge, invite }, { exitCode: 1, output: err.message });
      } finally {
        ideCmdEnvoi = false;
      }
    }

    // Bind IDE Mode controls
    $('#toggle-ide-mode')?.addEventListener('change', ev => {
      // Vague 3B: from Multi, turning IDE on opens the selected project in Solo with the IDE
      const wantIde = !!ev.currentTarget.checked;
      if (vueMultiActive && !wantIde) return;
      studioIdePref = wantIde;
      if (vueMultiActive) {
        fermerTousMenus();
        focusProjetDepuisMulti(portCibleSeance());
      }
      localStorage.setItem('studio_ide_mode', studioIdePref ? '1' : '0');
      sauverPrefs({ studioIdeMode: studioIdePref });
      if (studioIdePref && modeEditeur === 'diff' && fichierAffiche && fichierAffiche.existe) {
        modeEditeur = 'code';
        localStorage.setItem('studio_mode', 'code');
        sauverPrefs({ editorMode: 'code' });
      }
      majDispositionStudio();
      if (fichierAffiche) afficherFichierEditeur(fichierAffiche, false);
    });

    $('#ide-switch-edit')?.addEventListener('click', () => {
      modeEditeur = 'code';
      localStorage.setItem('studio_mode', 'code');
      sauverPrefs({ editorMode: 'code' });
      majDispositionStudio();
      if (fichierAffiche) afficherFichierEditeur(fichierAffiche, false).then(() => $('#ide-textarea')?.focus());
    });

    $('#ide-save-btn')?.addEventListener('click', () => sauverFichierIde(false));
    $('#ide-revert-btn')?.addEventListener('click', () => {
      if (!fichierAffiche) return;
      const chemin = fichierAffiche.chemin, d = ideDrafts.get(chemin);
      if (!d) return;
      confirmerAction(t('ui.confirm.ide_revert', { path: chemin }), () => {
        const enConflit = d.conflict;
        d.text = d.baseText;
        d.dirty = false;
        d.conflict = false;
        if (enConflit) rechargerBrouillon(chemin, d);
        if ($('#ide-textarea')?.dataset.chemin === chemin) {
          $('#ide-textarea').value = d.baseText;
          if ($('#ide-conflict-bar')) $('#ide-conflict-bar').hidden = true;
          rendreSurfaceIde(d.baseText, chemin);
        }
        majOngletsEditeur();
        majBarreStatutIde();
      }, { always: true });
    });

    $('#ide-conflict-reload')?.addEventListener('click', () => {
      if (!fichierAffiche) return;
      const target = fichierAffiche;
      confirmerAction(t('ui.confirm.ide_reload', { path: target.chemin }), async () => {
        ideDrafts.delete(target.chemin);
        if (fichierAffiche && fichierAffiche.chemin === target.chemin) {
          if ($('#ide-conflict-bar')) $('#ide-conflict-bar').hidden = true;
          await syncIdePourFichier(fichierAffiche, false);
        }
        majOngletsEditeur();
      }, { always: true });
    });
    $('#ide-conflict-overwrite')?.addEventListener('click', () => {
      if (!fichierAffiche) return;
      const chemin = fichierAffiche.chemin;
      confirmerAction(t('ui.confirm.ide_overwrite', { path: chemin }), () => sauverFichierIde(true, chemin), { always: true });
    });
    $('#ide-conflict-close')?.addEventListener('click', () => {
      if ($('#ide-conflict-bar')) $('#ide-conflict-bar').hidden = true;
    });

    const ideTa = $('#ide-textarea');
    if (ideTa) {
      ideTa.addEventListener('focus', () => {
        if (suivreDirect) { suivreDirect = false; majBoutonSuivre(); }
      });
      ideTa.addEventListener('scroll', syncScrollIde);
      ideTa.addEventListener('click', majBarreStatutIde);
      ideTa.addEventListener('keyup', majBarreStatutIde);
      ideTa.addEventListener('input', () => {
        const chemin = ideTa.dataset.chemin, d = ideDrafts.get(chemin);
        if (!d) return;
        d.text = ideTa.value;
        d.dirty = d.text !== d.baseText;
        if (suivreDirect) { suivreDirect = false; majBoutonSuivre(); }
        rendreSurfaceIde(d.text, chemin);
        syncScrollIde();
        majOngletsEditeur();
        majBarreStatutIde();
      });
      ideTa.addEventListener('keydown', ev => {
        if (ev.key === 'Tab') {
          ev.preventDefault();
          const start = ideTa.selectionStart;
          const end = ideTa.selectionEnd;
          const val = ideTa.value;
          if (!ev.shiftKey) {
            ideTa.value = val.slice(0, start) + '  ' + val.slice(end);
            ideTa.selectionStart = ideTa.selectionEnd = start + 2;
          } else {
            const lineStart = val.lastIndexOf('\n', Math.max(0, start - 1)) + 1;
            const linePrefix = val.slice(lineStart, lineStart + 2);
            const remove = linePrefix === '  ' ? 2 : (linePrefix.startsWith(' ') || linePrefix.startsWith('\t') ? 1 : 0);
            if (remove) {
              ideTa.value = val.slice(0, lineStart) + val.slice(lineStart + remove);
              ideTa.selectionStart = Math.max(lineStart, start - remove);
              ideTa.selectionEnd = Math.max(lineStart, end - remove);
            }
          }
          ideTa.dispatchEvent(new Event('input'));
        }
      });
    }

    $('#ide-new-file')?.addEventListener('click', async () => {
      if (!estModeIdeActif()) return;
      const raw = window.prompt(t('ui.studio.ide_new_file_prompt'), '');
      const rel = String(raw || '').trim();
      if (!rel) return;
      const encore = vueGardee();
      try {
        const r = await api('studio-file-op', { port: instancePort, op: 'create', path: rel });
        if (!r || !r.ok) { toast((r && r.error) || t('ui.err.request_failed'), true); return; }
        if (!encore()) return;
        ajouterFichier(r.path, true);
        rafraichirArbre = true;
        modeEditeur = 'code';
        localStorage.setItem('studio_mode', 'code');
        majDispositionStudio();
        ouvrirFichierParChemin(r.path);
        declencherSondeScene();
      } catch (err) { toast(err.message, true); }
    });

    $('#ide-rename-file')?.addEventListener('click', async () => {
      if (!estModeIdeActif() || !fichierAffiche || !fichierAffiche.chemin) return;
      const oldPath = fichierAffiche.chemin;
      const raw = window.prompt(t('ui.studio.ide_rename_prompt', { path: oldPath }), oldPath);
      const nextPath = String(raw || '').trim();
      if (!nextPath || nextPath === oldPath) return;
      const encore = vueGardee();
      try {
        const r = await api('studio-file-op', { port: instancePort, op: 'rename', path: oldPath, newPath: nextPath });
        if (!r || !r.ok) { toast((r && r.error) || t('ui.err.request_failed'), true); return; }
        if (!encore()) return;
        const draft = ideDrafts.get(oldPath);
        fermerOngletEditeur(oldPath);
        if (draft) ideDrafts.set(r.path, draft);
        rafraichirArbre = true;
        ajouterFichier(r.path, true);
        ouvrirFichierParChemin(r.path);
        declencherSondeScene();
      } catch (err) { toast(err.message, true); }
    });

    $('#ide-delete-file')?.addEventListener('click', () => {
      if (!estModeIdeActif() || !fichierAffiche || !fichierAffiche.chemin) return;
      const target = fichierAffiche.chemin;
      confirmerAction(t('ui.studio.ide_delete_confirm', { path: target }), async () => {
        const encore = vueGardee();
        try {
          const r = await api('studio-file-op', { port: instancePort, op: 'delete', path: target });
          if (!r || !r.ok) { toast((r && r.error) || t('ui.err.request_failed'), true); return; }
          if (!encore()) return;
          fermerOngletEditeur(target);
          rafraichirArbre = true;
          declencherSondeScene();
        } catch (err) { toast(err.message, true); }
      }, { always: !!ideDrafts.get(target)?.dirty });
    });

    $('#ide-term-bar')?.addEventListener('submit', ev => {
      ev.preventDefault();
      lancerCommandeIde($('#ide-term-input')?.value || '');
    });
    $('#ide-term-stop')?.addEventListener('click', () => {
      if (!ideActiveJob) return;
      const job = ideActiveJob;
      confirmerAction(t('ui.confirm.stop_job', { cmd: job.command || job.id }), async () => {
        const r = await api('mcp-arreter', { id: job.id, port: instancePort }).catch(e => ({ ok: false, message: e.message }));
        if (!r.ok) toast(r.message || r.error || t('ui.err.request_failed'), true);
      });
    });
    $('#ide-term-input')?.addEventListener('keydown', ev => {
      if (ev.ctrlKey && (ev.key === 'c' || ev.key === 'C') && ideActiveJob) {
        ev.preventDefault();
        api('mcp-arreter', { id: ideActiveJob.id, port: instancePort })
          .catch(e => ({ ok: false, message: e.message }))
          .then(r => { if (!r.ok) toast(r.message || r.error || t('ui.err.request_failed'), true); });
        return;
      }
      if (ideActiveJob) return;
      if (ev.key === 'ArrowUp' && ideCmdHistory.length) {
        ev.preventDefault();
        ideCmdHistIdx = Math.min(ideCmdHistory.length - 1, ideCmdHistIdx + 1);
        ev.currentTarget.value = ideCmdHistory[ideCmdHistIdx] || '';
      } else if (ev.key === 'ArrowDown') {
        ev.preventDefault();
        ideCmdHistIdx = Math.max(-1, ideCmdHistIdx - 1);
        ev.currentTarget.value = ideCmdHistIdx >= 0 ? (ideCmdHistory[ideCmdHistIdx] || '') : '';
      }
    });
    $('#btn-update-details')?.addEventListener('click', ouvrirSectionMisesAJour);
    $('#btn-updated-ok-close')?.addEventListener('click', () => {
      updJustUpdatedDismissed = true;
      if ($('#bandeau-updated-ok')) $('#bandeau-updated-ok').hidden = true;
    });
    $('#btn-update-install')?.addEventListener('click', ev => installerMiseAJour(ev.currentTarget, { stayOnTab: true }));
    $('#btn-upd-install')?.addEventListener('click', ev => installerMiseAJour(ev.currentTarget));
    $('#btn-upd-stage')?.addEventListener('click', ev => preTelechargerMiseAJour(ev.currentTarget));
    $('#btn-upd-rollback')?.addEventListener('click', ev => rollbackMiseAJour(ev.currentTarget));
    $('#btn-upd-check')?.addEventListener('click', ev => verifierMiseAJour(ev.currentTarget));
    $('#upd-channel')?.addEventListener('change', sauverPrefsUpdate);
    $('#upd-freq')?.addEventListener('change', sauverPrefsUpdate);
    $('#upd-auto-download')?.addEventListener('change', sauverPrefsUpdate);
    const setChangelogTech = val => {
      changelogShowTech = !!val;
      localStorage.setItem('changelog_tech', changelogShowTech ? '1' : '0');
      if ($('#upd-notes-tech')) $('#upd-notes-tech').checked = changelogShowTech;
      if ($('#changelog-tech')) $('#changelog-tech').checked = changelogShowTech;
      $('#upd-notes-view')?.classList.toggle('cl-hide-tech', !changelogShowTech);
      $('#changelog-body')?.classList.toggle('cl-hide-tech', !changelogShowTech);
      if ($('#modal-changelog') && !$('#modal-changelog').hidden && ($('#changelog-search')?.value || '').trim()) {
        majModalChangelog();
      }
    };
    $('#upd-notes-tech')?.addEventListener('change', ev => setChangelogTech(ev.currentTarget.checked));
    $('#changelog-tech')?.addEventListener('change', ev => setChangelogTech(ev.currentTarget.checked));
    $('#btn-upd-notes-expand')?.addEventListener('click', ouvrirModalChangelog);
    const handleNotesLinkClick = ev => {
      const hasNotes = !!(dernierUpdate && (dernierUpdate.releaseNotes || (Array.isArray(dernierUpdate.releases) && dernierUpdate.releases.length > 0)));
      if (hasNotes) {
        ev.preventDefault();
        fermerMenuUpdateTopbar();
        ouvrirModalChangelog();
      }
    };
    $('#btn-pop-upd-notes')?.addEventListener('click', handleNotesLinkClick);
    $('#btn-update-notes')?.addEventListener('click', handleNotesLinkClick);
    $('#upd-notes-link')?.addEventListener('click', handleNotesLinkClick);
    $('#carte-mises-a-jour')?.addEventListener('toggle', () => {
      if (dernierUpdate) majAffichageUpdate(dernierUpdate);
    });
    $('#changelog-fermer')?.addEventListener('click', fermerModalChangelog);
    $('#modal-changelog')?.addEventListener('click', ev => { if (ev.target === ev.currentTarget) fermerModalChangelog(); });
    $('#changelog-fullscreen')?.addEventListener('click', basculerPleinEcranChangelog);
    let clSearchTm = null;
    $('#changelog-search')?.addEventListener('input', () => {
      if (clSearchTm) clearTimeout(clSearchTm);
      clSearchTm = setTimeout(() => { clSearchTm = null; majModalChangelog(); }, 120);
    });
    $('#changelog-install-btn')?.addEventListener('click', ev => {
      fermerModalChangelog();
      installerMiseAJour(ev.currentTarget);
    });
    $('#btn-ajouter-tache')?.addEventListener('click', () => {
      const b = $('#btn-ajouter-tache');
      const name = ($('#tache-nom')?.value || '').trim();
      const program = ($('#tache-prog')?.value || '').trim();
      const args = ($('#tache-args')?.value || '').trim();
      const policy = $('#tache-auto')?.checked ? 'auto' : 'ask';
      avecChargement(b, async () => {
        const payload = { nom: 'ajouter-tache', name, program, args, policy };
        if (reglagesProjet) payload.project = reglagesProjet;
        const r = await api('action', payload).catch(e => ({ ok: false, message: e.message }));
        toast(r.message, !r.ok);
        if (r.ok) {
          if ($('#tache-nom')) $('#tache-nom').value = '';
          if ($('#tache-prog')) $('#tache-prog').value = '';
          if ($('#tache-args')) $('#tache-args').value = '';
          await chargerConfig();
          sonder();
        }
      });
    });

    // External MCP servers controls
    $('#filtre-mcp-decouverts')?.addEventListener('input', afficherServeursMcp);
    $('#btn-mcp-rescan')?.addEventListener('click', () => avecChargement($('#btn-mcp-rescan'), async () => {
      await chargerConfig();
    }));
    $('#btn-mcp-import-all')?.addEventListener('click', () => {
      const b = $('#btn-mcp-import-all');
      const names = discoveredMcpListe.filter(d => !d.alreadyConfigured && (!mcpHarnessFiltre || d.harness === mcpHarnessFiltre)).map(d => d.name);
      if (!names.length) return;
      avecChargement(b, async () => {
        const payload = { nom: 'importer-mcp', names, policy: 'ask' };
        if (reglagesProjet) payload.project = reglagesProjet;
        const r = await api('action', payload).catch(e => ({ ok: false, message: e.message }));
        toast(r.message, !r.ok);
        if (r.ok) { await chargerConfig(); sonder(); }
      });
    });
    const setMcpAddTab = (tab) => {
      const isJson = tab === 'json';
      $('#tab-mcp-form')?.setAttribute('aria-pressed', String(!isJson));
      $('#tab-mcp-json')?.setAttribute('aria-pressed', String(isJson));
      if ($('#pane-mcp-form')) $('#pane-mcp-form').hidden = isJson;
      if ($('#pane-mcp-json')) $('#pane-mcp-json').hidden = !isJson;
    };
    $('#tab-mcp-form')?.addEventListener('click', () => setMcpAddTab('form'));
    $('#tab-mcp-json')?.addEventListener('click', () => setMcpAddTab('json'));
    $('#mcp-in-transport')?.addEventListener('change', () => {
      const isHttp = $('#mcp-in-transport').value === 'http';
      if ($('#mcp-stdio-fields')) $('#mcp-stdio-fields').hidden = isHttp;
      if ($('#mcp-http-fields')) $('#mcp-http-fields').hidden = !isHttp;
      if ($('#mcp-in-env')) $('#mcp-in-env').hidden = isHttp;
      if ($('#mcp-in-headers')) $('#mcp-in-headers').hidden = !isHttp;
    });
    $('#btn-mcp-save-form')?.addEventListener('click', () => {
      const b = $('#btn-mcp-save-form');
      const payload = {
        nom: 'enregistrer-mcp',
        name: ($('#mcp-in-name')?.value || '').trim(),
        transport: $('#mcp-in-transport')?.value || 'stdio',
        command: ($('#mcp-in-cmd')?.value || '').trim(),
        args: ($('#mcp-in-args')?.value || '').trim(),
        cwd: ($('#mcp-in-cwd')?.value || '').trim(),
        url: ($('#mcp-in-url')?.value || '').trim(),
        policy: $('#mcp-in-policy')?.value || 'ask',
        timeoutMs: Number($('#mcp-in-timeout')?.value) || 10000,
        allowTools: ($('#mcp-in-allow')?.value || '').trim(),
        denyTools: ($('#mcp-in-deny')?.value || '').trim(),
        autoTools: ($('#mcp-in-auto')?.value || '').trim(),
        env: $('#mcp-in-env')?.value || '',
        headers: $('#mcp-in-headers')?.value || '',
        enabled: true
      };
      if (reglagesProjet) payload.project = reglagesProjet;
      avecChargement(b, async () => {
        const r = await api('action', payload).catch(e => ({ ok: false, message: e.message }));
        toast(r.message, !r.ok);
        if (r.ok) {
          for (const id of ['#mcp-in-name', '#mcp-in-cmd', '#mcp-in-args', '#mcp-in-cwd', '#mcp-in-url', '#mcp-in-allow', '#mcp-in-deny', '#mcp-in-auto', '#mcp-in-env', '#mcp-in-headers']) {
            if ($(id)) $(id).value = '';
          }
          await chargerConfig();
          sonder();
        }
      });
    });
    $('#btn-mcp-import-json')?.addEventListener('click', () => {
      const b = $('#btn-mcp-import-json');
      const raw = ($('#mcp-in-json')?.value || '').trim();
      const policy = $('#mcp-json-policy')?.value || 'ask';
      const payload = { nom: 'importer-mcp-json', raw, policy };
      if (reglagesProjet) payload.project = reglagesProjet;
      avecChargement(b, async () => {
        const r = await api('action', payload).catch(e => ({ ok: false, message: e.message }));
        toast(r.message, !r.ok);
        if (r.ok) {
          if ($('#mcp-in-json')) $('#mcp-in-json').value = '';
          await chargerConfig();
          sonder();
        }
      });
    });

    $('#btn-lsp-save')?.addEventListener('click', () => {
      const b = $('#btn-lsp-save');
      const payload = {
        nom: 'enregistrer-lsp',
        name: ($('#lsp-in-name')?.value || '').trim(),
        command: ($('#lsp-in-cmd')?.value || '').trim(),
        args: ($('#lsp-in-args')?.value || '').trim(),
        extensions: ($('#lsp-in-ext')?.value || '').trim(),
        languageIds: ($('#lsp-in-lang')?.value || '').trim(),
        cwd: ($('#lsp-in-cwd')?.value || '').trim(),
        timeoutMs: Number($('#lsp-in-timeout')?.value) || 12000,
        enabled: true
      };
      if (reglagesProjet) payload.project = reglagesProjet;
      avecChargement(b, async () => {
        const r = await api('action', payload).catch(e => ({ ok: false, message: e.message }));
        toast(r.message, !r.ok);
        if (r.ok) {
          for (const id of ['#lsp-in-name', '#lsp-in-cmd', '#lsp-in-args', '#lsp-in-ext', '#lsp-in-lang', '#lsp-in-cwd']) {
            if ($(id)) $(id).value = '';
          }
          await chargerConfig();
          sonder();
        }
      });
    });

    // Drag & Drop folder onto window (loads Launch folder without auto-starting)
    // Only what comes from outside the page counts: a tile, a card or selected text dragged here is not a project folder.
    let dragDepth = 0, glisseInterne = false;
    addEventListener('dragstart', () => { glisseInterne = true; }, true);
    addEventListener('dragend', () => { glisseInterne = false; }, true);
    addEventListener('pointermove', () => { glisseInterne = false; }, { capture: true, passive: true });   // `dragend` is lost when the dragged node was redrawn
    const texteVersChamp = ev => !!ev.target.closest?.('input, textarea') && !(ev.dataTransfer && [...ev.dataTransfer.types].includes('Files'));
    addEventListener('dragenter', ev => {
      if (glisseInterne || !ev.dataTransfer) return;
      dragDepth++;
      if ($('#drop-overlay')) $('#drop-overlay').hidden = false;
    });
    addEventListener('dragover', ev => { if (!glisseInterne && ev.dataTransfer && !texteVersChamp(ev)) ev.preventDefault(); });
    addEventListener('dragleave', () => {
      if (glisseInterne) return;
      dragDepth = Math.max(0, dragDepth - 1);
      if (dragDepth === 0 && $('#drop-overlay')) $('#drop-overlay').hidden = true;
    });
    addEventListener('drop', ev => {
      if (glisseInterne) return;
      dragDepth = 0;
      if ($('#drop-overlay')) $('#drop-overlay').hidden = true;
      if (texteVersChamp(ev)) return;
      ev.preventDefault();
      const dt = ev.dataTransfer;
      if (!dt) return;
      const txt = (dt.getData && (dt.getData('text/plain') || dt.getData('text/uri-list'))) || '';
      const f = dt.files && dt.files[0];
      let chemin = '';
      if (f && f.path) chemin = f.path;
      else if (txt && !/^https?:/i.test(txt.trim())) chemin = txt.trim().replace(/^file:\/\/\//i, '').replace(/\//g, '\\').replace(/^"|"$/g, '');
      if (chemin) {
        ouvrirOnglet('lancer');
        ouvrirAjoutProjet(true, true);
        if ($('#perm-dos')) {
          $('#perm-dos').value = chemin;
          $('#perm-dos').dispatchEvent(new Event('change'));
        }
        toast(nomDossier(chemin));
      } else if (f) {
        ouvrirOnglet('lancer');
        ouvrirAjoutProjet(true, true);
      }
    });

    $('#ed-chercher').addEventListener('click', ouvrirRechercheEditeur);
    $('#ed-recherche-fermer').addEventListener('click', fermerRechercheEditeur);
    let edRechTm = null;
    $('#ed-recherche-input').addEventListener('input', () => { clearTimeout(edRechTm); edRechTm = setTimeout(lancerRechercheEditeur, 120); });
    $('#ed-recherche-input').addEventListener('keydown', e => {
      if (e.key === 'Enter') { e.preventDefault(); allerMatchEditeur(edMatchIdx + (e.shiftKey ? -1 : 1)); }
      else if (e.key === 'Escape') { e.preventDefault(); fermerRechercheEditeur(); }
    });
    $('#ed-recherche-prev').addEventListener('click', () => allerMatchEditeur(edMatchIdx - 1));
    $('#ed-recherche-next').addEventListener('click', () => allerMatchEditeur(edMatchIdx + 1));
    $('#ed-annuler').addEventListener('click', () => {
      const btn = $('#ed-annuler');
      const id = Number(btn.dataset.changeId);
      if (!id) return;
      const targetPath = (fichierAffiche && fichierAffiche.chemin) ? fichierAffiche.chemin : `#${id}`;
      confirmerAction(t('ui.confirm.undo_file', { path: targetPath }), () => avecChargement(btn, async () => {
        const r = await api('mcp-annuler', { id, port: instancePort }).catch(e => ({ ok: false, message: e.message }));
        toast(r.message, !r.ok); await Promise.all([sonder(), sonderScene()]);
      }));
    });
    $('#appels-tous')?.addEventListener('click', () => setFiltreAppels('all'));
    $('#appels-erreurs')?.addEventListener('click', () => setFiltreAppels('errors'));
    $('#appels-lecture')?.addEventListener('click', () => setFiltreAppels('read'));
    $('#appels-ecriture')?.addEventListener('click', () => setFiltreAppels('write'));
    $('#filtre-appels').addEventListener('input', () => { if (dernierMcp) afficherAppelsFiltres(dernierMcp.derniers || []); });
    $('#filtre-appels').addEventListener('keydown', e => {
      if (e.key === 'Escape' && e.currentTarget.value) {
        e.currentTarget.value = '';
        if (dernierMcp) afficherAppelsFiltres(dernierMcp.derniers || []);
      }
    });

    // ---- v3.13.0 QoL: Undo all, Export calls, Rename modal, Doctor modal, Config Backup/Restore, Command Palette & Native Drop ----
    $('#btn-annuler-tout')?.addEventListener('click', () => {
      const btn = $('#btn-annuler-tout');
      const count = Number(btn.dataset.count || '0');
      if (!count) return;
      confirmerAction(t('ui.session.undo_all_confirm', { count }), () => avecChargement(btn, async () => {
        const r = await api('mcp-annuler-tout', { port: instancePort }).catch(e => ({ ok: false, message: e.message }));
        toast(r.message, !r.ok);
        await Promise.all([sonder(), sonderScene()]);
      }));
    });

    $('#btn-export-appels')?.addEventListener('click', () => {
      const liste = (dernierMcp && Array.isArray(dernierMcp.derniers)) ? dernierMcp.derniers : [];
      const q = ($('#filtre-appels')?.value || '').trim().toLowerCase();
      const filtres = liste.filter(a => {
        if (filtreAppelsMode === 'errors' && a.ok) return false;
        if (filtreAppelsMode === 'read' && categorieOutil(a.outil) !== 'read') return false;
        if (filtreAppelsMode === 'write' && categorieOutil(a.outil) !== 'write') return false;
        if (q && !`${a.outil} ${a.cible || ''}`.toLowerCase().includes(q)) return false;
        return true;
      });
      const payload = {
        exportedAt: new Date().toISOString(),
        project: dernierMcp?.dossier || '',
        port: instancePort || dernierMcp?.port || 0,
        filterMode: filtreAppelsMode,
        query: q,
        count: filtres.length,
        calls: filtres,
      };
      const blob = new Blob([JSON.stringify(payload, null, 2)], { type: 'application/json' });
      const url = URL.createObjectURL(blob);
      const a = Object.assign(document.createElement('a'), {
        href: url,
        download: `rebound-mcp-calls-${new Date().toISOString().slice(0, 19).replace(/[T:]/g, '-')}.json`
      });
      a.click();
      setTimeout(() => URL.revokeObjectURL(url), 30000);
      toast(t('ui.session.exported', { count: filtres.length }));
    });

    // Rename permanent project modal
    let renommerCible = null;
    function fermerRenommer() {
      if ($('#modal-renommer')) $('#modal-renommer').hidden = true;
      renommerCible = null;
    }
    window.fermerRenommer = fermerRenommer;
    function majApercuRenommer() {
      const slug = slugifierDossier($('#renommer-input')?.value || '') || 'project';
      if ($('#renommer-apercu')) $('#renommer-apercu').textContent = t('ui.perm.rename_preview', { slug });
    }
    window.ouvrirRenommer = p => {
      renommerCible = p;
      majIconeProjetEl($('#renommer-ico'), p.dossier || '');
      if ($('#renommer-dossier')) $('#renommer-dossier').textContent = p.dossier;
      if ($('#renommer-input')) {
        $('#renommer-input').value = p.slug || '';
        majApercuRenommer();
      }
      if ($('#modal-renommer')) $('#modal-renommer').hidden = false;
      setTimeout(() => { $('#renommer-input')?.focus(); $('#renommer-input')?.select(); }, 20);
    };
    async function validerRenommer() {
      if (!renommerCible) return;
      const slug = ($('#renommer-input')?.value || '').trim();
      const btn = $('#renommer-valider');
      await avecChargement(btn, async () => {
        const r = await api('action', { nom: 'renommer-permanente', id: renommerCible.id, slug }).catch(e => ({ ok: false, message: e.message }));
        toast(r.message, !r.ok);
        if (r.ok) { fermerRenommer(); await sonder(); }
      });
    }
    $('#renommer-input')?.addEventListener('input', majApercuRenommer);
    $('#renommer-input')?.addEventListener('keydown', e => { if (e.key === 'Enter') { e.preventDefault(); validerRenommer(); } });
    $('#renommer-valider')?.addEventListener('click', validerRenommer);
    $('#renommer-annuler')?.addEventListener('click', fermerRenommer);
    $('#renommer-fermer')?.addEventListener('click', fermerRenommer);
    $('#modal-renommer')?.addEventListener('click', ev => { if (ev.target === ev.currentTarget) fermerRenommer(); });

    // Remove permanent project modal (keep settings vs wipe all saved config)
    let supprProjCible = null;
    function fermerSupprimerProjet() {
      if ($('#modal-supprimer-projet')) $('#modal-supprimer-projet').hidden = true;
      supprProjCible = null;
    }
    window.fermerSupprimerProjet = fermerSupprimerProjet;
    window.ouvrirSupprimerProjet = p => {
      supprProjCible = p;
      majIconeProjetEl($('#suppr-proj-ico'), p.dossier || '');
      if ($('#suppr-proj-slug')) $('#suppr-proj-slug').textContent = `/${p.slug}`;
      if ($('#suppr-proj-dossier')) $('#suppr-proj-dossier').textContent = p.dossier || '';
      const ovCount = Number(p.overrideCount || 0);
      if ($('#suppr-proj-cfg-info')) {
        $('#suppr-proj-cfg-info').textContent = ovCount > 0
          ? t('ui.perm.delete_cfg_count', { count: ovCount })
          : t('ui.perm.delete_cfg_none');
      }
      if ($('#modal-supprimer-projet')) $('#modal-supprimer-projet').hidden = false;
      setTimeout(() => { $('#suppr-proj-garder')?.focus(); }, 20);
    };
    async function executerSuppressionProjet(supprimerConfig) {
      if (!supprProjCible) return;
      const cible = supprProjCible;
      const btn = supprimerConfig ? $('#suppr-proj-purger') : $('#suppr-proj-garder');
      await avecChargement(btn, async () => {
        const r = await api('action', {
          nom: 'supprimer-permanente',
          id: cible.id,
          supprimerConfig: !!supprimerConfig,
        }).catch(e => ({ ok: false, message: e.message }));
        toast(r.message, !r.ok);
        if (r.ok) {
          fermerSupprimerProjet();
          if (supprimerConfig) {
            const normTarget = normPath(cible.dossier);
            favorisDossiers = favorisDossiers.filter(f => normPath(f) !== normTarget);
            localStorage.setItem('dossiers_favoris', JSON.stringify(favorisDossiers));
            if (typeof majPucesFavoris === 'function') majPucesFavoris();
            if (reglagesProjet && normPath(reglagesProjet) === normTarget) {
              choisirPortee('');
            }
            if (instancePort === cible.port) {
              choisirProjet(0, { memoriser: false });
              localStorage.removeItem('instance_port');
            }
            await chargerConfig();
          }
          await sonder();
        }
      });
    }
    $('#suppr-proj-garder')?.addEventListener('click', () => executerSuppressionProjet(false));
    $('#suppr-proj-purger')?.addEventListener('click', () => executerSuppressionProjet(true));
    $('#suppr-proj-annuler')?.addEventListener('click', fermerSupprimerProjet);
    $('#suppr-proj-fermer')?.addEventListener('click', fermerSupprimerProjet);
    $('#modal-supprimer-projet')?.addEventListener('click', ev => { if (ev.target === ev.currentTarget) fermerSupprimerProjet(); });

    // Doctor (Health Check) modal
    let dernierDoctorJson = null;
    async function ouvrirDoctor() {
      const modal = $('#modal-doctor'), corps = $('#doctor-corps');
      if (!modal || !corps) return;
      modal.hidden = false;
      corps.replaceChildren(Object.assign(document.createElement('p'), { className: 'doux', textContent: t('ui.doctor.loading') }));
      const report = await api('doctor').catch(e => ({ erreur: e.message }));
      dernierDoctorJson = report;
      if (report.erreur) {
        corps.replaceChildren(Object.assign(document.createElement('p'), { className: 'alerte', textContent: report.erreur }));
        return;
      }
      const env = report.environment || {};
      const cfg = report.configured || {};
      const perms = Array.isArray(report.permanentProjects) ? report.permanentProjects : [];
      const mkCard = (title, badge, ok, lines) => {
        const c = Object.assign(document.createElement('div'), { className: 'doctor-card ' + (ok ? 'ok' : 'warn') });
        const h = Object.assign(document.createElement('div'), { className: 'doctor-card-head' });
        h.append(
          Object.assign(document.createElement('strong'), { textContent: title }),
          Object.assign(document.createElement('span'), { className: 'badge-mode', textContent: badge })
        );
        c.append(h);
        for (const l of lines.filter(Boolean)) {
          c.append(Object.assign(document.createElement('span'), { className: 'doux', textContent: l }));
        }
        return c;
      };
      const grid = Object.assign(document.createElement('div'), { className: 'doctor-grid' });
      grid.append(
        mkCard(
          t('ui.doctor.card_engine'),
          cfg.engine || env.recommendedEngine || 'none',
          !!(env.anySandboxReady || cfg.engine === 'none'),
          [
            `Docker: ${env.dockerRunning ? 'OK' : (env.dockerInstalled ? 'stopped' : 'missing')}`,
            `Podman: ${env.podmanRunning ? 'OK' : (env.podmanInstalled ? 'stopped' : 'missing')}`,
            env.os === 'linux'
              ? `bwrap: ${env.bwrapReady ? 'OK' : (env.bwrapInstalled ? 'installed' : 'no')}`
              : `WSL2+bwrap: ${env.wslDistroReady ? 'OK' : (env.wslAvailable ? 'available' : 'no')}`,
          ]
        ),
        mkCard(
          t('ui.doctor.card_tunnel'),
          cfg.tunnel || env.recommendedTunnel || 'cloudflare',
          !!(env.tailscaleFunnelEnabled || env.cloudflaredInstalled || cfg.tunnel === 'none'),
          [
            `Tailscale Funnel: ${env.tailscaleFunnelEnabled ? 'OK (' + (env.tailscaleHost || '') + ')' : (env.tailscaleInstalled ? 'needs login/funnel' : 'missing')}`,
            `Cloudflare: ${env.cloudflaredInstalled ? 'installed' : 'on-demand'}`,
          ]
        ),
        mkCard(
          t('ui.doctor.card_desktop'),
          env.interactiveDesktop ? 'OK' : 'Headless',
          !!env.interactiveDesktop,
          [
            `OCR: ${env.ocrEngine || 'none'}`,
            `ffmpeg: ${env.hasFfmpeg ? 'installed' : 'missing'}`,
          ]
        ),
        mkCard(
          t('ui.doctor.card_projects'),
          `${report.runningInstances || 0} active / ${perms.length} saved`,
          true,
          [
            `OS: ${env.os || '-'} · v${report.version || appVersion}`,
            `Desktop shortcut: ${env.shortcutExists ? 'ready' : 'not created'}`,
          ]
        ),
      );
      const pfc = report.publicFunnelCheck || {};
      if (pfc.checked) {
        const routes = Array.isArray(pfc.routes) ? pfc.routes : [];
        const okRoutes = routes.filter(r => r && r.reachable === true).length;
        const pubOk = !pfc.rootRouteBlocked && pfc.wellKnownOk !== false && (routes.length === 0 || okRoutes === routes.length);
        const pubCard = mkCard(
          t('ui.doctor.card_public_funnel'),
          pubOk ? 'OK' : 'ISSUE',
          pubOk,
          [
            `Public IP: ${pfc.publicIp || 'DNS fallback'}`,
            `/.well-known: ${pfc.rootRouteBlocked ? 'BLOCKED (' + (pfc.rootProxyTarget || '/') + ')' : (pfc.wellKnownOk ? 'OK' : 'timeout')}`,
            `Routes: ${routes.length ? okRoutes + '/' + routes.length + ' reachable' : 'none active'}`,
          ]
        );
        if (pfc.rootRouteBlocked) {
          const fixBtn = Object.assign(document.createElement('button'), {
            type: 'button',
            className: 'mini-btn danger',
            textContent: t('ui.doctor.fix_root_btn'),
          });
          fixBtn.addEventListener('click', async () => {
            fixBtn.disabled = true;
            const res = await api('action', { nom: 'nettoyer-route-racine' }).catch(e => ({ ok: false, message: e.message }));
            toast(res.message || '', !res.ok);
            await ouvrirDoctor();
            await sonder();
          });
          pubCard.append(fixBtn);
        }
        grid.append(pubCard);
      }
      const wrap = document.createDocumentFragment();
      wrap.append(grid);
      const steps = Array.isArray(report.nextSteps) ? report.nextSteps : [];
      wrap.append(Object.assign(document.createElement('h3'), { textContent: t('ui.doctor.next_steps') }));
      if (steps.length) {
        const ul = Object.assign(document.createElement('ul'), { className: 'doctor-steps' });
        for (const s of steps) ul.append(Object.assign(document.createElement('li'), { textContent: typeof s === 'string' ? s : JSON.stringify(s) }));
        wrap.append(ul);
      } else {
        wrap.append(Object.assign(document.createElement('p'), { className: 'doux', textContent: t('ui.doctor.all_good') }));
      }
      corps.replaceChildren(wrap);
    }
    window.ouvrirDoctor = ouvrirDoctor;
    $('#btn-doctor')?.addEventListener('click', ouvrirDoctor);
    $('#doctor-rescan')?.addEventListener('click', ouvrirDoctor);
    $('#doctor-fermer')?.addEventListener('click', () => { if ($('#modal-doctor')) $('#modal-doctor').hidden = true; });
    $('#modal-doctor')?.addEventListener('click', ev => { if (ev.target === ev.currentTarget) ev.currentTarget.hidden = true; });
    $('#doctor-copier')?.addEventListener('click', () => {
      if (dernierDoctorJson) copierTexte(JSON.stringify(dernierDoctorJson, null, 2));
    });

    // Config Backup & Restore (token-free)
    async function telechargerBackup() {
      const data = await api('config-backup').catch(e => ({ erreur: e.message }));
      if (data.erreur) { toast(data.erreur, true); return; }
      const blob = new Blob([JSON.stringify(data, null, 2)], { type: 'application/json' });
      const url = URL.createObjectURL(blob);
      const a = Object.assign(document.createElement('a'), {
        href: url,
        download: `rebound-mcp-backup-${new Date().toISOString().slice(0, 10)}.json`
      });
      a.click();
      setTimeout(() => URL.revokeObjectURL(url), 30000);
      toast(t('ui.settings.backup_done'));
    }
    $('#btn-backup-cfg')?.addEventListener('click', telechargerBackup);
    $('#btn-restore-cfg')?.addEventListener('click', () => $('#input-restore-cfg')?.click());
    $('#input-restore-cfg')?.addEventListener('change', async ev => {
      const file = ev.currentTarget.files && ev.currentTarget.files[0];
      ev.currentTarget.value = '';
      if (!file) return;
      const txt = await file.text().catch(() => '');
      let parsed = null;
      try { parsed = JSON.parse(txt); } catch { toast(t('srv.err.backup_invalid'), true); return; }
      confirmerAction(t('ui.settings.restore_confirm_file', { name: file.name }), async () => {
        const r = await api('config-restore', parsed).catch(e => ({ ok: false, message: e.message }));
        toast(r.message, !r.ok);
        if (r.ok) { await chargerConfig(); await sonder(); }
      });
    });

    // Universal Command Palette (Ctrl+K) & File Quick-Open (Ctrl+P)
    let paletteMode = 'cmd';
    let paletteItems = [];
    let paletteIdx = 0;

    function collecterFichiersArbre() {
      const out = [];
      if (!racine) return out;
      const walk = (n, prefix) => {
        for (const [k, v] of n.enfants) {
          const full = prefix ? `${prefix}/${k}` : k;
          if (v.enfants) walk(v, full);
          else out.push(full);
          if (out.length >= 2500) return;
        }
      };
      walk(racine, '');
      return out;
    }

    function construireItemsPalette(rawQuery) {
      let mode = paletteMode;
      let q = (rawQuery || '').trim();
      if (q.startsWith('>')) { mode = 'cmd'; q = q.slice(1).trim(); }
      else if (q.startsWith('@')) { mode = 'files'; q = q.slice(1).trim(); }
      const normFold = s => String(s || '').normalize('NFD').replace(/[\u0300-\u036f]/g, '').toLowerCase();
      const ql = normFold(q);
      if ($('#palette-mode-pill')) {
        $('#palette-mode-pill').textContent = t(mode === 'files' ? 'ui.palette.mode_files' : 'ui.palette.mode_cmd');
      }
      if ($('#palette-input')) {
        $('#palette-input').placeholder = t(mode === 'files' ? 'ui.palette.placeholder_files' : 'ui.palette.placeholder');
      }

      const items = [];
      if (mode === 'files') {
        const files = collecterFichiersArbre();
        for (const f of files) {
          const fl = normFold(f);
          if (ql && !fl.includes(ql)) continue;
          const touched = fichiersTouches.get(f);
          const ico = touched ? (touched.etat === 'n' ? '✨' : touched.etat === 'd' ? '🗑️' : touched.etat === 'r' ? '👁' : '✏️') : '📄';
          const parts = f.split('/');
          const name = parts.pop();
          const dir = parts.join('/');
          const nl = normFold(name);
          const score = ql ? (nl.startsWith(ql) ? 3 : nl.includes(ql) ? 2 : 1) : (touched ? 2 : 1);
          items.push({
            group: t('ui.palette.grp_files'),
            ico,
            title: name,
            sub: dir,
            kbd: touched ? touched.etat.toUpperCase() : '',
            score,
            run: () => { ouvrirOnglet('studio'); ouvrirFichierParChemin(f); }
          });
        }
        items.sort((a, b) => b.score - a.score || a.title.localeCompare(b.title));
        return items.slice(0, 60);
      }

      // 1. Projects (permanent + running)
      const perms = (dernierMcp && Array.isArray(dernierMcp.permanentes)) ? dernierMcp.permanentes : [];
      for (const p of perms) {
        const name = nomDossier(p.dossier);
        if (p.actif) {
          items.push({
            group: t('ui.palette.grp_projects'),
            projDir: p.dossier,
            ico: '✦',
            title: t('ui.palette.cmd_studio', { name }),
            sub: `/${p.slug} · ${p.dossier}`,
            kbd: `:${p.port}`,
            run: () => {
              if (instancePort !== p.port) choisirProjet(p.port);
              ouvrirOnglet('studio'); sonder(); sonderScene();
            }
          });
          if (p.linkReady) {
            items.push({
              group: t('ui.palette.grp_projects'),
              projDir: p.dossier,
              ico: '🔗',
              title: t('ui.palette.cmd_copy', { name }),
              sub: p.lienApercu || `/${p.slug}`,
              kbd: 'MCP',
              run: async () => {
                const r = await api('action', { nom: 'lien-permanente', id: p.id }).catch(e => ({ ok: false, message: e.message }));
                toast(r.message, !r.ok);
              }
            });
          }
          items.push({
            group: t('ui.palette.grp_projects'),
            projDir: p.dossier,
            ico: '↻',
            title: t('ui.palette.cmd_restart', { name }),
            sub: `/${p.slug}`,
            run: () => confirmerAction(t('ui.confirm.restart_project', { name }), async () => {
              const r = await api('action', { nom: 'redemarrer-permanente', id: p.id }).catch(e => ({ ok: false, message: e.message }));
              toast(r.message, !r.ok); await sonder();
            })
          });
          items.push({
            group: t('ui.palette.grp_projects'),
            projDir: p.dossier,
            ico: '⏹',
            title: t('ui.palette.cmd_stop', { name }),
            sub: `/${p.slug}`,
            run: () => confirmerAction(t('ui.confirm.stop_project', { name }), async () => {
              const r = await api('action', { nom: 'arreter-permanente', id: p.id }).catch(e => ({ ok: false, message: e.message }));
              toast(r.message, !r.ok); await sonder();
            })
          });
        } else {
          items.push({
            group: t('ui.palette.grp_projects'),
            projDir: p.dossier,
            ico: '▶',
            title: t('ui.palette.cmd_start', { name }),
            sub: `/${p.slug} · ${p.dossier}`,
            run: async () => {
              const r = await api('action', { nom: 'demarrer-permanente', id: p.id }).catch(e => ({ ok: false, message: e.message }));
              toast(r.message, !r.ok); await sonder();
            }
          });
        }
        items.push({
          group: t('ui.palette.grp_projects'),
          projDir: p.dossier,
          ico: '⚙',
          title: t('ui.palette.cmd_settings', { name }),
          sub: p.dossier,
          run: () => ouvrirReglagesProjet(p.dossier)
        });
      }

      // 2. Quick actions
      items.push(
        { group: t('ui.palette.grp_actions'), ico: '📄', title: t('ui.palette.cmd_quick_open'), sub: '', kbd: 'Ctrl+P', run: () => ouvrirPalette('files') },
        { group: t('ui.palette.grp_actions'), ico: '🩺', title: t('ui.palette.cmd_doctor'), sub: '', run: ouvrirDoctor },
        { group: t('ui.palette.grp_actions'), ico: '⬇', title: t('ui.palette.cmd_backup'), sub: '', run: telechargerBackup },
        { group: t('ui.palette.grp_actions'), ico: '🧭', title: t('ui.palette.cmd_guide'), sub: '', run: () => ouvrirGuide(true) },
        { group: t('ui.palette.grp_actions'), ico: '🔌', title: t('ui.palette.cmd_integrate'), sub: '', run: () => ouvrirOnglet('integrer') },
      );
      if (dernierMcp && dernierMcp.enMarche) {
        items.push(
          {
            group: t('ui.palette.grp_actions'),
            ico: '🔒',
            title: t('ui.palette.cmd_toggle_ro'),
            sub: nomDossier(dernierMcp.dossier),
            run: () => { $('#mcp-lecture')?.click(); }
          },
          {
            group: t('ui.palette.grp_actions'),
            ico: '🐚',
            title: t('ui.palette.cmd_toggle_shell'),
            sub: nomDossier(dernierMcp.dossier),
            run: () => { if ($('#mcp-shell') && !$('#mcp-shell').disabled) $('#mcp-shell').click(); }
          },
        );
        const activeTunnelMode = String(dernierMcp.tunnel || '').toLowerCase();
        if (activeTunnelMode === 'cloudflare' || activeTunnelMode === 'funnel') {
          items.push({
            group: t('ui.palette.grp_actions'),
            ico: '🔄',
            title: t('ui.palette.cmd_reconnect_tunnel'),
            sub: activeTunnelMode === 'cloudflare' ? 'Cloudflare Quick Tunnel' : 'Tailscale Funnel',
            run: () => {
              const btn = $('#barre-tunnel-pill') || $('#btn-reconnect-tailscale');
              if (activeTunnelMode === 'cloudflare') return lancerReconnexionCloudflare(btn);
              return lancerReconnexionTailscale(btn);
            }
          });
        }
      }
      if (peutMulti()) {
        items.push({
          group: t('ui.palette.grp_nav'),
          ico: '⊞',
          title: t('ui.palette.cmd_toggle_multi'),
          sub: '',
          kbd: 'Ctrl+M',
          run: () => { ouvrirOnglet('studio'); basculerVueMulti(!vueMultiActive); }
        });
      }

      // 3. Navigation & display
      items.push(
        { group: t('ui.palette.grp_nav'), ico: '📁', title: t('ui.tab.projects'), sub: '', kbd: 'Alt+1', run: () => ouvrirOnglet('lancer') },
        { group: t('ui.palette.grp_nav'), ico: '✦', title: t('ui.tab.studio'), sub: '', kbd: 'Alt+2', run: () => ouvrirOnglet('studio') },
        { group: t('ui.palette.grp_nav'), ico: '🌐', title: t('ui.tab.browser'), sub: '', kbd: 'Alt+5', run: () => ouvrirOnglet('navigateur') },
        { group: t('ui.palette.grp_nav'), ico: '🔌', title: t('ui.bar.integrate'), sub: '', kbd: 'Alt+3', run: () => ouvrirOnglet('integrer') },
        { group: t('ui.palette.grp_nav'), ico: '⚡', title: t('ui.studio.session_drawer_heading'), sub: t('ui.tab.studio'), run: () => ouvrirOnglet('seance') },
        { group: t('ui.palette.grp_nav'), ico: '⚙', title: t('ui.tab.settings'), sub: '', kbd: 'Alt+4', run: () => ouvrirOnglet('reglages') },
        {
          group: t('ui.palette.grp_nav'),
          ico: '🌐',
          title: t('ui.palette.cmd_toggle_lang'),
          sub: langue === 'fr' ? 'FR → EN' : 'EN → FR',
          run: () => { $(langue === 'fr' ? '#btn-lang-en' : '#btn-lang-fr')?.click(); }
        },
      );

      if (!ql) return items.slice(0, 60);
      return items
        .filter(it => normFold(`${it.title} ${it.sub} ${it.group}`).includes(ql))
        .slice(0, 60);
    }

    function rendrePalette() {
      const listEl = $('#palette-list');
      if (!listEl) return;
      paletteItems = construireItemsPalette($('#palette-input')?.value || '');
      if (paletteIdx >= paletteItems.length) paletteIdx = Math.max(0, paletteItems.length - 1);
      if (!paletteItems.length) {
        listEl.replaceChildren(Object.assign(document.createElement('p'), { className: 'doux perm-vide', textContent: t('ui.palette.empty') }));
        return;
      }
      const frag = document.createDocumentFragment();
      let lastGroup = '';
      paletteItems.forEach((it, idx) => {
        if (it.group !== lastGroup) {
          lastGroup = it.group;
          frag.append(Object.assign(document.createElement('div'), { className: 'palette-group', textContent: it.group }));
        }
        const btn = Object.assign(document.createElement('button'), {
          type: 'button',
          className: 'palette-item' + (idx === paletteIdx ? ' actif' : ''),
        });
        btn.setAttribute('role', 'option');
        btn.setAttribute('aria-selected', String(idx === paletteIdx));
        const main = Object.assign(document.createElement('div'), { className: 'palette-item-main' });
        if (it.projDir) {
          const icoWrap = Object.assign(document.createElement('span'), { className: 'palette-item-ico palette-item-ico-proj' });
          icoWrap.append(creerIconeProjet(it.projDir, 'palette-proj-ico', 18));
          if (it.ico) icoWrap.append(Object.assign(document.createElement('span'), { className: 'palette-proj-act', textContent: it.ico }));
          main.append(icoWrap);
        } else {
          main.append(Object.assign(document.createElement('span'), { className: 'palette-item-ico', textContent: it.ico || '•' }));
        }
        const txt = Object.assign(document.createElement('div'), { className: 'palette-item-txt' });
        txt.append(Object.assign(document.createElement('span'), { className: 'palette-item-title', textContent: it.title }));
        if (it.sub) txt.append(Object.assign(document.createElement('span'), { className: 'palette-item-sub', textContent: it.sub }));
        main.append(txt);
        btn.append(main);
        if (it.kbd) btn.append(Object.assign(document.createElement('span'), { className: 'palette-item-kbd', textContent: it.kbd }));
        btn.addEventListener('mouseenter', () => { paletteIdx = idx; majSelectionPalette(false); });
        btn.addEventListener('click', () => executerPalette(idx));
        frag.append(btn);
      });
      listEl.replaceChildren(frag);
    }

    let palettePrevFocus = null;
    function majSelectionPalette(scroll = true) {
      const items = [...document.querySelectorAll('#palette-list .palette-item')];
      items.forEach((el, i) => {
        const actif = i === paletteIdx;
        el.classList.toggle('actif', actif);
        el.setAttribute('aria-selected', String(actif));
        if (actif && scroll) scrollDansConteneur(el, $('#palette-list'), 'nearest', false);
      });
    }

    function ouvrirPalette(mode = 'cmd') {
      const modal = $('#modal-palette'), inp = $('#palette-input');
      if (!modal || !inp) return;
      if (!modal.hidden && paletteMode === mode) {
        fermerPalette(true);
        return;
      }
      if (modal.hidden) {
        palettePrevFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      }
      fermerTousMenus();
      paletteMode = mode;
      paletteIdx = 0;
      modal.hidden = false;
      inp.value = '';
      rendrePalette();
      const listEl = $('#palette-list');
      if (listEl) listEl.scrollTop = 0;
      setTimeout(() => inp.focus(), 10);
    }
    function fermerPalette(restoreFocus = false) {
      if ($('#modal-palette')) $('#modal-palette').hidden = true;
      if (restoreFocus && palettePrevFocus && palettePrevFocus.isConnected) {
        try { palettePrevFocus.focus(); } catch {}
      }
      palettePrevFocus = null;
    }
    window.ouvrirPalette = ouvrirPalette;
    window.fermerPalette = () => fermerPalette(true);
    function executerPalette(idx) {
      const it = paletteItems[idx];
      if (!it) return;
      fermerPalette(false);
      Promise.resolve(it.run()).catch(e => toast(e.message, true));
    }

    $('#btn-palette')?.addEventListener('click', () => ouvrirPalette('cmd'));
    const lancerReconnexionTailscale = btn => avecChargement(btn, async () => {
      const r = await api('action', { nom: 'reparer-tailscale' }).catch(e => ({ ok: false, message: e.message }));
      toast(r.message, !r.ok);
      await sonder();
    });
    const lancerReconnexionCloudflare = btn => avecChargement(btn, async () => {
      const r = await api('action', { nom: 'reparer-tunnel' }).catch(e => ({ ok: false, message: e.message }));
      toast(r.message, !r.ok);
      await sonder();
    });
    $('#btn-reconnect-tailscale')?.addEventListener('click', ev => lancerReconnexionTailscale(ev.currentTarget));
    $('#barre-tunnel-pill')?.addEventListener('click', ev => {
      if (ev.currentTarget.disabled) return;
      const mode = String((dernierMcp && dernierMcp.tunnel) || '').toLowerCase();
      if (mode === 'cloudflare') lancerReconnexionCloudflare(ev.currentTarget);
      else lancerReconnexionTailscale(ev.currentTarget);
    });
    $('#btn-fix-root-funnel')?.addEventListener('click', ev => avecChargement(ev.currentTarget, async () => {
      const r = await api('action', { nom: 'nettoyer-route-racine' }).catch(e => ({ ok: false, message: e.message }));
      toast(r.message, !r.ok);
      await sonder();
    }));
    $('#palette-mode-pill')?.addEventListener('click', () => {
      const next = paletteMode === 'files' ? 'cmd' : 'files';
      paletteMode = next;
      paletteIdx = 0;
      const inp = $('#palette-input');
      if (inp) {
        inp.value = inp.value.replace(/^[>@]\s*/, '');
        inp.focus();
      }
      rendrePalette();
      if ($('#palette-list')) $('#palette-list').scrollTop = 0;
    });
    $('#palette-fermer')?.addEventListener('click', () => fermerPalette(true));
    $('#modal-palette')?.addEventListener('click', ev => { if (ev.target === ev.currentTarget) fermerPalette(true); });
    $('#palette-input')?.addEventListener('input', () => { paletteIdx = 0; rendrePalette(); });
    $('#palette-input')?.addEventListener('keydown', e => {
      if (e.key === 'ArrowDown') { e.preventDefault(); if (paletteItems.length) { paletteIdx = (paletteIdx + 1) % paletteItems.length; majSelectionPalette(true); } }
      else if (e.key === 'ArrowUp') { e.preventDefault(); if (paletteItems.length) { paletteIdx = (paletteIdx - 1 + paletteItems.length) % paletteItems.length; majSelectionPalette(true); } }
      else if (e.key === 'Enter') { e.preventDefault(); executerPalette(paletteIdx); }
      else if (e.key === 'Escape') { e.preventDefault(); fermerPalette(true); }
    });

    // Native desktop window hooks (drag & drop real OS folders + tray "Open Studio")
    window.__reboundOpenTab = tab => { if (ORDRE_ONGLETS.includes(tab)) ouvrirOnglet(tab); };
    window.__reboundNativeDrag = active => { if ($('#drop-overlay')) $('#drop-overlay').hidden = !active; };
    window.__reboundNativeDrop = async dirs => {
      if ($('#drop-overlay')) $('#drop-overlay').hidden = true;
      if (!Array.isArray(dirs) || !dirs.length) return;
      ouvrirOnglet('lancer');
      if (dirs.length === 1) {
        ouvrirAjoutProjet(true, true);
        if ($('#perm-dos')) {
          $('#perm-dos').value = dirs[0];
          $('#perm-dos').dispatchEvent(new Event('change'));
          $('#perm-dos').focus();
        }
        toast(nomDossier(dirs[0]));
        return;
      }
      let added = 0;
      for (const dir of dirs) {
        const r = await api('action', { nom: 'ajouter-permanente', dossier: dir, slug: '', demarrer: false, autostart: true }).catch(() => null);
        if (r && r.ok) added++;
      }
      if (added > 0) { toast(t('ui.drop.multi_added', { count: added })); await sonder(); }
    };

    TEXTES = await fetch('./textes.json').then(r => r.json());
    await chargerConfig();
    chargerEnregistrements();
    appliquerModeEmbedModulaire();
    brancherPostMessageEmbed();
    await sonder();
    if (ongletActuel === 'integrer' && typeof rendrePanneauIntegrer === 'function') {
      rendrePanneauIntegrer();
    }
    document.dispatchEvent(new Event('rebound-ready'));
    chargerEnv(false).then(() => {
      if (!onboardingAutoChecked && !onboardingDone && !EMBED_MODE && !URL_TAB) {
        onboardingAutoChecked = true;
        ouvrirGuide(false);
      }
    });
    const basePoll = URL_POLL_MS > 0 ? URL_POLL_MS : 4000;
    setInterval(() => { if (!document.hidden) sonder(); }, basePoll);
    let sondeScene = false, sceneTimer = null, directTimer = null, dernierActifTs = Date.now();
    async function declencherSondeScene() {
      if (sondeScene || document.hidden) return;
      sondeScene = true;
      try { await sonderScene(); }
      catch (e) { $('#ed-titre').textContent = t('ui.studio.live_interrupted', { err: e.message }); }
      finally { sondeScene = false; }
    }
    const boucleScene = async () => {
      if (document.hidden) { sceneTimer = null; return; }
      if (!vueMultiActive) await declencherSondeScene();
      const actif = $('#zone-studio').classList.contains('travaille') || enJeu;
      if (actif) dernierActifTs = Date.now();
      const reposMs = Date.now() - dernierActifTs;
      const surStudio = ongletActuel === 'studio';
      const unfocused = typeof document.hasFocus === 'function' && !document.hasFocus();
      const delai = (!surStudio || vueMultiActive)
        ? 4000
        : unfocused
          ? (actif ? 1800 : 4000)
          : (actif ? 500 : (reposMs > 15000 ? 2500 : 1200));
      sceneTimer = setTimeout(boucleScene, delai);
    };
    boucleScene();

    const boucleMulti = async () => {
      if (document.hidden) { multiTimer = null; fermerFluxMultiSSE(); return; }
      let actif = false;
      if (ongletActuel === 'studio' && peutMulti()) {
        syncFluxMultiSSE();
        if (!multiSseActif) {
          try { actif = await sonderMultiMaintenant(); } catch {}
        } else if (vueMultiActive && vueMultiActifsSeulement) {
          rendreGrilleMulti(false);
        }
      } else {
        fermerFluxMultiSSE();
      }
      const unfocused = typeof document.hasFocus === 'function' && !document.hasFocus();
      const delai = multiSseActif
        ? 4500
        : vueMultiActive
          ? (unfocused ? (actif ? 2400 : 4500) : (actif ? 1100 : 2600))
          : (ongletActuel === 'studio' && peutMulti() ? 4500 : 5000);
      multiTimer = setTimeout(boucleMulti, delai);
    };
    boucleMulti();

    const boucleDirect = async () => {
      if (document.hidden) { directTimer = null; return; }
      let actif = false;
      if (!vueMultiActive) {
        try {
          const mcpData = await fetchMcpLatest();
          const res = mcpData ? afficherDirect(mcpData) : null;
          actif = !!(res && res.actif);
          if (actif) dernierActifTs = Date.now();
          if (res && res.nouveauxAppels) { dernierActifTs = Date.now(); declencherSondeScene(); }
        } catch {}
      }
      const reposMs = Date.now() - dernierActifTs;
      const unfocused = typeof document.hasFocus === 'function' && !document.hasFocus();
      const delai = vueMultiActive
        ? 3000
        : unfocused
          ? (actif ? 1500 : 4000)
          : (actif ? 450 : (reposMs > 15000 ? 2800 : 1400));
      directTimer = setTimeout(boucleDirect, delai);
    };
    boucleDirect();

    const syncFocusPerf = () => {
      const blurred = document.hidden || (typeof document.hasFocus === 'function' && !document.hasFocus());
      document.body.classList.toggle('hors-focus', blurred);
    };
    window.addEventListener('blur', syncFocusPerf);
    window.addEventListener('focus', () => {
      syncFocusPerf();
      dernierActifTs = Date.now();
    });
    syncFocusPerf();

    let netDebounceTimer = null;
    window.addEventListener('online', () => {
      clearTimeout(netDebounceTimer);
      netDebounceTimer = setTimeout(() => {
        api('action', { nom: 'verifier-reseau' }).catch(() => null).finally(() => sonder());
      }, 600);
    });
    window.addEventListener('offline', () => {
      if (dernierReseau) dernierReseau.enLigne = false;
      else dernierReseau = { enLigne: false, recuperation: false, note: 'offline' };
      majPiluleTunnel(dernierMcp);
    });

    document.body.classList.toggle('en-veille', document.hidden);
    document.addEventListener('visibilitychange', () => {
      const cache = document.hidden;
      document.body.classList.toggle('en-veille', cache);
      if (cache) {
        fermerFluxMultiSSE();
      } else {
        dernierActifTs = Date.now();
        api('action', { nom: 'verifier-reseau' }).catch(() => null);
        sonder();
        if (!sceneTimer) boucleScene();
        if (!directTimer) boucleDirect();
        syncFluxMultiSSE();
        if (!multiTimer) boucleMulti();
      }
    });
  } catch (e) {
    document.dispatchEvent(new Event('rebound-ready'));
    $('#connexion').hidden = false; $('#connexion').textContent = t('ui.banner.connect_failed', { err: e.message });
  }
})();

// ---- Unified Accessible Tooltip Layer (hover + keyboard focus, viewport-clamped) ----
function initTooltips() {
  if (document.getElementById('ui-tooltip')) return;
  const tipEl = document.createElement('div');
  tipEl.id = 'ui-tooltip';
  tipEl.className = 'ui-tooltip';
  tipEl.setAttribute('role', 'tooltip');
  tipEl.hidden = true;
  document.body.appendChild(tipEl);

  let activeTarget = null;
  let showTimer = 0;
  let lastHideTs = 0;

  function findTipHost(node) {
    if (!node || node.nodeType !== 1) return null;
    const el = node.closest('[data-tooltip], [title]');
    if (!el) return null;
    if (el.hasAttribute('title')) {
      const raw = el.getAttribute('title');
      if (raw) el.dataset.tooltip = raw;
      else delete el.dataset.tooltip;
      el.removeAttribute('title');
    }
    return el.dataset.tooltip ? el : null;
  }

  function positionTip(target) {
    const r = target.getBoundingClientRect();
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const margin = 8;
    const gap = 6;
    const tw = tipEl.offsetWidth || 160;
    const th = tipEl.offsetHeight || 28;
    let left = r.left + (r.width - tw) / 2;
    left = Math.max(margin, Math.min(vw - tw - margin, left));
    let top = r.bottom + gap;
    if (top + th > vh - margin && r.top - th - gap >= margin) {
      top = r.top - th - gap;
    } else {
      top = Math.max(margin, Math.min(vh - th - margin, top));
    }
    tipEl.style.left = Math.round(left) + 'px';
    tipEl.style.top = Math.round(top) + 'px';
  }

  function showTip(target, immediate) {
    clearTimeout(showTimer);
    const text = target && target.dataset ? target.dataset.tooltip : '';
    if (!text) { hideTip(); return; }
    const warm = (Date.now() - lastHideTs) < 350;
    const delay = (immediate || warm) ? 0 : 240;
    const reveal = () => {
      if (activeTarget !== target || !document.contains(target)) return;
      tipEl.textContent = target.dataset.tooltip || '';
      if (!tipEl.textContent) return;
      tipEl.hidden = false;
      positionTip(target);
      tipEl.classList.add('visible');
      target.setAttribute('aria-describedby', 'ui-tooltip');
    };
    activeTarget = target;
    if (delay === 0) reveal();
    else showTimer = setTimeout(reveal, delay);
  }

  function hideTip() {
    clearTimeout(showTimer);
    if (activeTarget) {
      if (activeTarget.getAttribute('aria-describedby') === 'ui-tooltip') {
        activeTarget.removeAttribute('aria-describedby');
      }
      activeTarget = null;
    }
    if (!tipEl.hidden) {
      tipEl.classList.remove('visible');
      tipEl.hidden = true;
      lastHideTs = Date.now();
    }
  }

  document.addEventListener('pointerover', ev => {
    const host = findTipHost(ev.target);
    if (host && host !== activeTarget) showTip(host, false);
  }, true);
  document.addEventListener('pointerout', ev => {
    if (!activeTarget) return;
    const rel = ev.relatedTarget;
    if (rel && activeTarget.contains(rel)) return;
    if (ev.target === activeTarget || activeTarget.contains(ev.target)) hideTip();
  }, true);
  document.addEventListener('focusin', ev => {
    const host = findTipHost(ev.target);
    if (host) showTip(host, true);
  }, true);
  document.addEventListener('focusout', () => hideTip(), true);
  document.addEventListener('pointerdown', () => hideTip(), true);
  document.addEventListener('keydown', ev => { if (ev.key === 'Escape') hideTip(); }, true);
  window.addEventListener('scroll', () => hideTip(), true);
  window.addEventListener('resize', () => hideTip());
}
initTooltips();
