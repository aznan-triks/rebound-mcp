// Lazy-loaded native ES module for the Browser tab: the pages of the browser that is already open, seen and used here.
// The picture arrives on one long answer (api/browser/live); gestures leave by api/browser/act, one call at a time so
// that they reach the page in the order they were made. Nothing runs while the tab is hidden.

const LIST_EVERY = 3000;
const RETRY_EVERY = 1500;
const OPENING_LIMIT = 15000;
const RESIZE_WAIT = 250;
const MAX_EVENTS_PER_CALL = 60;
const BUTTONS = ['left', 'middle', 'right', 'back', 'forward'];

let ctx = null;
let ui = null;
let visible = false;
let browsers = [];
let listed = '';
let chosen = null; // { browser, tab }
let live = null; // { abort, session, width, height, top, zoom }
let listTimer = 0;
let retryTimer = 0;
let queue = [];
let sending = false;
let agents = []; // of every project, to tell who works from which tab
let sites = []; // where rebound-mcp is injected: { name, url }
let adding = ''; // group whose "+" is open
let known = null; // tabs already seen as chosen: a new one was chosen in the browser, it comes up here

const el = (tag, cls, text) => Object.assign(document.createElement(tag), { className: cls || '', textContent: text || '' });
const browserOf = id => browsers.find(b => b.id === id);
const tabOf = c => browserOf(c?.browser)?.tabs.find(x => x.id === c.tab);

async function act(op, more = {}) {
  const r = await ctx.api('browser/act', { browser: chosen?.browser, tab: chosen?.tab, session: live?.session, op, ...more });
  if (!r.ok) throw new Error(r.error || ctx.t('ui.err.request_failed'));
  return r.result;
}
const tell = e => ctx.toast(e.message, true);
const order = (op, more) => act(op, more).catch(tell);

// ---- List of tabs ----
async function refreshList() {
  clearTimeout(listTimer);
  if (!visible) return;
  try {
    const r = await ctx.api('browser/tabs');
    browsers = r.browsers || [];
    agents = r.agents || [];
    sites = r.sites || [];
    ui.root.dataset.offline = '';
  } catch {
    ui.root.dataset.offline = 'yes';
  }
  if (!visible) return;
  const shown = shownTabs();
  const fresh = known && shown.find(x => !known.has(x.tab));
  known = new Set(shown.map(x => x.tab));
  const now = tabOf(chosen);
  if (fresh) choose(fresh);
  else if (!now || (browserOf(chosen.browser).live && !now.shown)) choose(shown[0] || null);
  else renderList();
  if (document.activeElement !== ui.address) showAddress(tabOf(chosen)?.url);
  listTimer = setTimeout(refreshList, LIST_EVERY);
}

/** The tabs the user chose to see here, the last one chosen first. */
function shownTabs() {
  return browsers.flatMap(b => b.tabs.filter(x => x.shown).map(x => ({ browser: b.id, tab: x.id, rank: x.shown })))
    .sort((a, b) => b.rank - a.rank);
}

async function showTab(b, x) {
  const at = { browser: b.id, tab: x.id };
  if (b.live && !x.shown) {
    try { await act('show', at); } catch (e) { tell(e); return; }
    x.shown = 1 + Math.max(0, ...browsers.flatMap(o => o.tabs.map(y => y.shown || 0)));
    known?.add(x.id);
  }
  choose(at);
}

async function hideTab(b, x) {
  try { await act('hide', { browser: b.id, tab: x.id }); } catch (e) { tell(e); return; }
  x.shown = 0;
  known?.delete(x.id);
  if (chosen?.tab === x.id) choose(shownTabs()[0] || null);
  else renderList();
}

// ---- Who is who ----

/** The tabs of a browser, one group per profile. */
function groupsOf(b) {
  const groups = new Map();
  for (const x of b.tabs) {
    const key = `${b.id}|${x.profile?.folder || x.context || ''}`;
    if (!groups.has(key)) groups.set(key, { key, profile: x.profile || null, tabs: [] });
    groups.get(key).tabs.push(x);
  }
  if (!groups.size) groups.set(b.id, { key: b.id, profile: null, tabs: [] });
  return [...groups.values()];
}

function profileName(b, g) {
  if (g.profile) return g.profile.name;
  return b.live && g.tabs.length ? ctx.t('ui.browser.profile_unknown') : '';
}

/** Everything that tells a tab from the others, in the words shown. */
function identity(b, x) {
  const { t } = ctx;
  const own = ctx.agentsDeLOnglet(agents, x, browsers.flatMap(o => o.tabs));
  const at = own[0];
  const idle = at && !at.active ? ctx.duree(Math.floor((at.idleSec || 0) / 60) * 60) : '';
  return {
    title: ctx.titreDiscussion(x.title) || t('ui.browser.new_chat'),
    site: x.site,
    profile: x.profile?.name || '',
    account: x.account || '',
    project: [...new Set(own.map(a => a.project))].join(', '),
    state: !at ? '' : at.active ? t('ui.browser.agent_works') : (at.idleSec || 0) < 60 ? t('ui.browser.agent_just') : t('ui.browser.agent_idle', { dur: idle }),
    works: Boolean(at?.active),
    color: at ? ctx.couleurAgent(at.id) : '',
  };
}

function agentLine(who) {
  const line = el('span', 'nav-onglet-agent');
  const dot = el('i', `nav-point${who.works ? ' actif' : ''}`);
  dot.style.setProperty('--sess-c', who.color);
  line.append(dot, el('span', '', `${who.project} · ${who.state}`));
  return line;
}

function tabButton(b, x, who) {
  const on = chosen?.browser === b.id && chosen?.tab === x.id;
  const row = el('button', 'nav-onglet');
  row.type = 'button';
  row.dataset.tab = x.id;
  row.setAttribute('aria-current', on ? 'true' : 'false');
  const hint = b.live && !x.shown ? ctx.t('ui.browser.show_here') : '';
  row.title = [who.title, [who.site, who.account].filter(Boolean).join(' · '), who.project && `${who.project} · ${who.state}`, x.url, hint].filter(Boolean).join('\n');
  row.append(el('span', 'nav-onglet-titre', who.title), el('span', 'nav-onglet-site', [who.site, who.account].filter(Boolean).join(' · ')));
  if (who.project) row.append(agentLine(who));
  row.addEventListener('click', () => showTab(b, x));
  if (!x.shown) return row;
  const line = el('div', 'nav-active');
  const stop = el('button', 'mini-btn nav-arreter', '×');
  stop.type = 'button';
  stop.title = ctx.t('ui.browser.stop_showing');
  stop.setAttribute('aria-label', stop.title);
  stop.addEventListener('click', () => hideTab(b, x));
  line.append(row, stop);
  return line;
}

function groupHead(b, g) {
  const { t } = ctx;
  const head = el('div', 'nav-navigateur-tete');
  const name = profileName(b, g);
  const who = el('div', 'nav-profil');
  const mail = g.profile?.account || '';
  who.append(el('strong', '', name || b.name));
  if (name) who.append(el('span', 'doux', [b.name, mail].filter(Boolean).join(' · ')));
  who.title = [name && t('ui.browser.in_profile', { profile: name }), b.name, mail, g.profile?.folder].filter(Boolean).join('\n');
  const add = el('button', 'mini-btn', '+');
  add.type = 'button';
  add.title = name ? t('ui.browser.new_chat_in', { profile: name }) : t('ui.browser.new_chat');
  add.setAttribute('aria-label', add.title);
  add.setAttribute('aria-expanded', String(adding === g.key));
  add.addEventListener('click', () => { adding = adding === g.key ? '' : g.key; renderList(); });
  head.append(who, add);
  return head;
}

function siteChoice(b, g) {
  const row = el('div', 'nav-sites');
  for (const s of sites) {
    const go = el('button', 'mini-btn', s.name);
    go.type = 'button';
    go.addEventListener('click', () => { adding = ''; renderList(); openTab(b, g, s); });
    row.append(go);
  }
  return row;
}

function renderList() {
  const { t } = ctx;
  const view = browsers.map(b => ({ b, groups: groupsOf(b).map(g => ({ g, tabs: g.tabs.map(x => ({ x, who: identity(b, x) })) })) }));
  renderWho();
  const sign = JSON.stringify([view, chosen, adding, document.documentElement.lang]);
  if (sign === listed) return;
  listed = sign;
  const focused = document.activeElement?.closest?.('.nav-onglet')?.dataset.tab;
  const blocks = view.flatMap(({ b, groups }) => groups.map(({ g, tabs }) => {
    const block = el('section', 'nav-navigateur');
    block.append(groupHead(b, g));
    if (adding === g.key) block.append(siteChoice(b, g));
    if (!b.live) block.append(el('p', 'doux nav-note', t('ui.browser.list_only')));
    if (b.error) block.append(el('p', 'doux nav-note', b.error));
    else if (!tabs.length) block.append(el('p', 'doux nav-note', t('ui.browser.no_tab')));
    block.append(...tabs.map(({ x, who }) => tabButton(b, x, who)));
    return block;
  }));
  ui.list.replaceChildren(...blocks);
  if (focused) ui.list.querySelector(`[data-tab="${CSS.escape(focused)}"]`)?.focus({ preventScroll: true });
}

/** Above the picture: whose page this is. */
function renderWho() {
  const b = browserOf(chosen?.browser);
  const x = tabOf(chosen);
  ui.who.hidden = !x;
  if (!x) { ui.who.replaceChildren(); return; }
  const { t } = ctx;
  const who = identity(b, x);
  const chip = (label, value) => {
    if (!value) return null;
    const c = el('span', 'nav-puce');
    c.append(el('span', 'doux', label), el('strong', '', value));
    c.title = `${label} ${value}`;
    return c;
  };
  const parts = [
    chip(t('ui.browser.who_profile'), who.profile || (b.live ? t('ui.browser.profile_unknown') : '')),
    chip(t('ui.browser.who_site'), who.site),
    chip(t('ui.browser.who_account'), who.account || x.profile?.account),
    who.project ? agentLine(who) : null,
  ].filter(Boolean);
  const sign = parts.map(p => p.textContent).join('|') + who.color + who.works;
  if (ui.who.dataset.sign === sign) return;
  ui.who.dataset.sign = sign;
  ui.who.replaceChildren(...parts);
}

async function openTab(b, group, site) {
  const before = new Set(b.tabs.map(x => x.id));
  try {
    await act('open', { browser: b.id, tab: group.tabs[0]?.id || '', url: site.url });
  } catch (e) {
    tell(e);
    return;
  }
  ctx.toast(ctx.t('ui.browser.opening_site', { site: site.name }));
  const end = Date.now() + OPENING_LIMIT;
  while (visible && Date.now() < end) {
    await refreshList();
    const fresh = browserOf(b.id)?.tabs.find(x => !before.has(x.id));
    if (fresh) { await showTab(browserOf(b.id), fresh); return; }
    await new Promise(r => setTimeout(r, 400));
  }
  if (visible) ctx.toast(ctx.t('ui.browser.not_inside_yet', { site: site.name }), true);
}

// ---- The chosen page ----
function choose(next) {
  const same = next?.browser === chosen?.browser && next?.tab === chosen?.tab;
  chosen = next ? { browser: next.browser, tab: next.tab } : null;
  renderList();
  if (same && live) return;
  stopLive();
  showAddress(tabOf(chosen)?.url);
  showDialog(null);
  const b = browserOf(chosen?.browser);
  for (const x of ui.pageButtons) x.disabled = !b?.live;
  for (const x of ui.tabButtons) x.disabled = !b;
  ui.address.disabled = !b?.live;
  ui.screen.hidden = true;
  if (!b) say(!browsers.length ? 'none' : browsers.some(x => x.tabs.length) ? 'choose' : 'no_tab');
  else if (!b.live) say('no_picture', { browser: b.name });
  else { say('opening'); startLive(); }
}

function say(key, vars) {
  ui.message.hidden = !key;
  if (!key) return;
  ui.messageTitle.textContent = ctx.t(`ui.browser.${key}`, vars);
  ui.messageText.textContent = ctx.t(`ui.browser.${key}_help`, vars);
  ui.integrate.hidden = key !== 'none' && key !== 'no_picture';
}

function stageSize() {
  const r = ui.stage.getBoundingClientRect();
  const dpr = window.devicePixelRatio || 1;
  return { width: Math.round(r.width * dpr), height: Math.round(r.height * dpr) };
}

function stopLive() {
  clearTimeout(retryTimer);
  live?.abort.abort();
  live = null;
  queue = [];
}

async function startLive() {
  const mine = { abort: new AbortController(), session: '', width: 0, height: 0, top: 0, zoom: 1 };
  live = mine;
  const { width, height } = stageSize();
  const q = new URLSearchParams({ browser: chosen.browser, tab: chosen.tab, width, height });
  let problem = '';
  try {
    const r = await fetch(`./api/browser/live?${q}`, { headers: { 'X-Token': ctx.JETON }, signal: mine.abort.signal });
    if (!(r.headers.get('content-type') || '').includes('event-stream')) {
      problem = (await r.json().catch(() => ({}))).error || r.statusText;
    } else {
      await readEvents(r.body, (name, data) => { if (live === mine) return onEvent(mine, name, data); });
    }
  } catch (e) {
    problem = e.message;
  }
  if (live !== mine) return;
  live = null;
  say('lost');
  if (problem) ui.messageText.textContent = problem;
  await refreshList();
  if (visible && chosen && !live) {
    clearTimeout(retryTimer);
    retryTimer = setTimeout(() => { if (visible && chosen && !live) startLive(); }, RETRY_EVERY);
  }
}

async function readEvents(body, onEvent) {
  const reader = body.pipeThrough(new TextDecoderStream()).getReader();
  let parts = [];
  for (;;) {
    const { value, done } = await reader.read();
    if (done) return;
    // A picture comes in many pieces: they are joined once, when its end is there.
    parts.push(value);
    if (!value.includes('\n')) continue;
    const blocks = parts.join('').split('\n\n');
    parts = [blocks.pop()];
    for (const block of blocks) {
      const name = /^event: ?(.*)$/m.exec(block)?.[1];
      const data = /^data: ?(.*)$/m.exec(block)?.[1];
      if (name && data) await onEvent(name, JSON.parse(data));
    }
  }
}

async function onEvent(mine, name, data) {
  if (name === 'ready') mine.session = data.session;
  else if (name === 'frame') await draw(mine, data);
  else if (name === 'zoom') mine.zoom = data.zoom;
  else if (name === 'page') { if (document.activeElement !== ui.address) showAddress(data.url); }
  else if (name === 'dialog') showDialog(data.open ? data : null);
  else if (name === 'gone') mine.session = '';
}

async function draw(mine, frame) {
  if (!frame.data) return;
  const bytes = Uint8Array.from(atob(frame.data), c => c.charCodeAt(0));
  const picture = await createImageBitmap(new Blob([bytes], { type: 'image/jpeg' }));
  if (live !== mine) { picture.close(); return; }
  Object.assign(mine, { width: frame.width, height: frame.height, top: frame.top || 0 });
  const c = ui.screen;
  if (c.width !== picture.width || c.height !== picture.height) { c.width = picture.width; c.height = picture.height; }
  c.getContext('2d', { alpha: false }).drawImage(picture, 0, 0);
  picture.close();
  if (c.hidden) { c.hidden = false; say(''); }
  c.dataset.frames = Number(c.dataset.frames || 0) + 1;
}

function showAddress(url) { ui.address.value = url && url !== 'about:blank' ? url : ''; }

function showDialog(d) {
  ui.dialog.hidden = !d;
  if (!d) return;
  ui.dialogText.textContent = d.message || ctx.t('ui.browser.leave_page');
  ui.dialogCancel.hidden = d.kind === 'alert';
  ui.dialogValue.hidden = d.kind !== 'prompt';
  ui.dialogValue.value = d.value || '';
  (d.kind === 'prompt' ? ui.dialogValue : ui.dialogOk).focus();
}
function answerDialog(accept) {
  order('dialog', { accept, value: ui.dialogValue.value });
  showDialog(null);
  ui.keys.focus({ preventScroll: true });
}

// ---- Gestures ----
function push(ev) {
  if (!live?.session) return;
  const last = queue[queue.length - 1];
  if (ev.type === 'mouseMoved' && last?.type === 'mouseMoved') queue[queue.length - 1] = ev;
  else if (ev.type === 'mouseWheel' && last?.type === 'mouseWheel') {
    queue[queue.length - 1] = { ...ev, deltaX: last.deltaX + ev.deltaX, deltaY: last.deltaY + ev.deltaY };
  } else queue.push(ev);
  flush();
}
async function flush() {
  if (sending) return;
  sending = true;
  try {
    while (queue.length) await act('input', { events: queue.splice(0, MAX_EVENTS_PER_CALL) });
  } catch (e) {
    queue = [];
    tell(e);
  } finally {
    sending = false;
  }
}

const modifiers = e => (e.altKey ? 1 : 0) | (e.ctrlKey ? 2 : 0) | (e.metaKey ? 4 : 0) | (e.shiftKey ? 8 : 0);

function place(e) {
  const r = ui.screen.getBoundingClientRect();
  return {
    x: Math.round((e.clientX - r.left) / r.width * live.width / live.zoom),
    y: Math.round(((e.clientY - r.top) / r.height * live.height - live.top) / live.zoom),
    modifiers: modifiers(e),
  };
}

let held = false;
function onMouse(type, e) {
  if (!live?.width) return;
  const button = type === 'mouseMoved' ? BUTTONS.find((_, i) => e.buttons & [1, 4, 2, 8, 16][i]) : BUTTONS[e.button];
  push({ type, ...place(e), button, buttons: e.buttons, clickCount: type === 'mouseMoved' ? 0 : Math.max(1, e.detail) });
}

function bindMouse() {
  const s = ui.screen;
  s.addEventListener('mousedown', e => {
    e.preventDefault();
    ui.keys.focus({ preventScroll: true });
    held = true;
    onMouse('mousePressed', e);
  });
  // A selection dragged out of the picture still ends.
  addEventListener('mousemove', e => { if (visible && (held || e.target === s)) onMouse('mouseMoved', e); });
  addEventListener('mouseup', e => {
    if (!held) return;
    held = e.buttons !== 0;
    onMouse('mouseReleased', e);
  });
  s.addEventListener('contextmenu', e => e.preventDefault());
  s.addEventListener('wheel', e => {
    e.preventDefault();
    if (!live?.width) return;
    const unit = e.deltaMode === 1 ? 40 : e.deltaMode === 2 ? live.height : 1;
    push({ type: 'mouseWheel', ...place(e), deltaX: e.deltaX * unit, deltaY: e.deltaY * unit });
  }, { passive: false });
}

// Keys that act on this tab as they would in the browser itself.
function ownShortcut(e) {
  const ctrl = (e.ctrlKey || e.metaKey) && !e.altKey;
  if (e.key === 'F5' || (ctrl && e.key.toLowerCase() === 'r')) return () => order('reload');
  if (ctrl && e.key.toLowerCase() === 'l') return () => { ui.address.focus(); ui.address.select(); };
  if (e.altKey && e.key === 'ArrowLeft') return () => order('back');
  if (e.altKey && e.key === 'ArrowRight') return () => order('forward');
  return null;
}

function onKey(type, e) {
  // Alt+1..5 and F11 stay with rebound-mcp: the way out of the page for the keyboard.
  if ((e.altKey && /^[1-5]$/.test(e.key)) || e.key === 'F11') return;
  e.stopPropagation();
  if (e.isComposing || ['Process', 'Dead', 'Unidentified'].includes(e.key)) return;
  const ctrl = e.ctrlKey || e.metaKey;
  const altGr = e.getModifierState('AltGraph');
  if (ctrl && !altGr && e.key.toLowerCase() === 'v') return; // the paste event brings the text
  e.preventDefault();
  const own = ownShortcut(e);
  if (own) { if (type === 'keyDown' && !e.repeat) own(); return; }
  const printable = [...e.key].length === 1 && (altGr || !(ctrl || e.altKey));
  push({
    type, key: e.key, code: e.code, keyCode: e.keyCode, repeat: e.repeat,
    modifiers: altGr ? modifiers(e) & 8 : modifiers(e),
    text: type !== 'keyDown' ? '' : printable ? e.key : e.key === 'Enter' && !ctrl ? '\r' : '',
  });
}

function bindKeys() {
  const k = ui.keys;
  const sendTyped = () => { if (k.value) push({ type: 'text', text: k.value }); k.value = ''; };
  k.addEventListener('keydown', e => onKey('keyDown', e));
  k.addEventListener('keyup', e => onKey('keyUp', e));
  k.addEventListener('input', e => { if (!e.isComposing) sendTyped(); });
  k.addEventListener('compositionend', sendTyped);
  k.addEventListener('paste', e => {
    e.preventDefault();
    e.stopPropagation();
    const text = e.clipboardData?.getData('text/plain');
    if (text) push({ type: 'text', text });
  });
}

// ---- Panel ----
function build() {
  const $ = ctx.$;
  ui = {
    root: $('#panneau-navigateur'), list: $('#nav-liste'), stage: $('#nav-scene'), screen: $('#nav-ecran'), keys: $('#nav-clavier'),
    address: $('#nav-adresse'), who: $('#nav-qui'), message: $('#nav-message'), messageTitle: $('#nav-message-titre'), messageText: $('#nav-message-texte'),
    integrate: $('#nav-integrer'), dialog: $('#nav-dialogue'), dialogText: $('#nav-dialogue-texte'), dialogValue: $('#nav-dialogue-valeur'),
    dialogOk: $('#nav-dialogue-ok'), dialogCancel: $('#nav-dialogue-annuler'),
    pageButtons: ['#nav-precedent', '#nav-suivant', '#nav-recharger'].map(x => $(x)),
    tabButtons: ['#nav-montrer', '#nav-fermer'].map(x => $(x)),
  };
  ui.pageButtons[0].addEventListener('click', () => order('back'));
  ui.pageButtons[1].addEventListener('click', () => order('forward'));
  ui.pageButtons[2].addEventListener('click', () => order('reload'));
  ui.tabButtons[0].addEventListener('click', () => order('focus'));
  ui.tabButtons[1].addEventListener('click', () => {
    const title = tabOf(chosen)?.title || '';
    ctx.confirmerAction(ctx.t('ui.browser.close_confirm', { title }), async () => { await order('close'); setTimeout(refreshList, 200); });
  });
  $('#nav-barre').addEventListener('submit', e => {
    e.preventDefault();
    order('navigate', { url: ui.address.value });
    ui.keys.focus({ preventScroll: true });
  });
  ui.address.addEventListener('focus', () => ui.address.select());
  ui.dialog.addEventListener('submit', e => { e.preventDefault(); answerDialog(true); });
  ui.dialogCancel.addEventListener('click', () => answerDialog(false));
  bindMouse();
  bindKeys();
  let sizeTimer = 0;
  new ResizeObserver(() => {
    clearTimeout(sizeTimer);
    sizeTimer = setTimeout(() => { if (live?.session) act('size', stageSize()).catch(() => {}); }, RESIZE_WAIT);
  }).observe(ui.stage);
  document.addEventListener('visibilitychange', () => setShown(!ui.root.hidden));
}

function setShown(shown) {
  const now = shown && !document.hidden;
  if (now === visible) return;
  visible = now;
  clearTimeout(listTimer);
  if (!now) { stopLive(); return; }
  if (chosen && browserOf(chosen.browser)?.live) startLive();
  refreshList();
}

/** Called each time the Browser tab is shown (or redrawn in another language) and each time it is left. */
export function showBrowserPanel(shown, context) {
  ctx = context;
  if (!ui) { if (!shown) return; build(); }
  setShown(shown);
  if (shown) { listed = ''; renderList(); if (!browsers.length) say('none'); }
}
