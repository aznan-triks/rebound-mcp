// Real headless-browser E2E & QA suite for rebound-mcp Web UI (driven over CDP, zero npm deps).
// Copies the built Rust binary to an isolated scratch dir (exercising 100% embedded `include_bytes!`
// assets just like the public release exe), launches real MCP + UI servers, drives headless
// Edge/Chrome/Chromium across all tabs/modals/SSE/lazy-modules/MCP live edits, and fails on ANY
// uncaught exception, unhandled rejection, console error, or failed local HTTP request.
'use strict';

const { spawn } = require('child_process');
const fs = require('fs');
const net = require('net');
const os = require('os');
const path = require('path');

const ROOT = __dirname;
const SRC_BIN = path.join(ROOT, 'rust', 'target', 'release', process.platform === 'win32' ? 'easy-mcp.exe' : 'easy-mcp');

function findBrowser() {
  if (process.env.REBOUND_QA_BROWSER && fs.existsSync(process.env.REBOUND_QA_BROWSER)) {
    return process.env.REBOUND_QA_BROWSER;
  }
  const cands = process.platform === 'win32'
    ? [
        'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe',
        'C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe',
        'C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe',
        'C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe',
        'C:\\Program Files\\BraveSoftware\\Brave-Browser\\Application\\brave.exe',
      ]
    : process.platform === 'darwin'
      ? [
          '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
          '/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge',
          '/Applications/Brave Browser.app/Contents/MacOS/Brave Browser',
        ]
      : [
          '/usr/bin/google-chrome',
          '/usr/bin/google-chrome-stable',
          '/usr/bin/chromium',
          '/usr/bin/chromium-browser',
          '/usr/bin/microsoft-edge',
        ];
  return cands.find(p => fs.existsSync(p)) || null;
}

const freePort = () => new Promise((res, rej) => {
  const s = net.createServer();
  s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => res(p)); });
  s.on('error', rej);
});

const sleep = ms => new Promise(r => setTimeout(r, ms));

// A shared build machine stalls for seconds at a time: every wait of the checks is that much longer there.
const PATIENCE = process.env.CI || process.env.REBOUND_QA_SLOW ? 3 : 1;

// REBOUND_QA_SLOW=<number> holds each answer of the app for a random time, the same ones for the same number:
// finds here what only a slow computer shows.
const ANSWERS_SLOWED = seed => `(() => {
  let s = ${Number(seed) || 1};
  const rnd = () => { s = (s * 1103515245 + 12345) % 2147483648; return s / 2147483648; };
  const vrai = window.fetch.bind(window);
  window.fetch = async (...a) => {
    const attente = String(a[0]?.url || a[0]).includes('/api/') || String(a[0]).startsWith('./api') ? (rnd() < 0.12 ? 900 : 350) * rnd() : 0;
    const r = await vrai(...a);
    if (attente) await new Promise(f => setTimeout(f, attente));
    return r;
  };
})()`;

async function waitFor(fn, timeoutMs = 15000, stepMs = 120) {
  const deadline = Date.now() + timeoutMs * PATIENCE;
  let lastErr = null;
  while (Date.now() < deadline) {
    try {
      const val = await fn();
      if (val) return val;
    } catch (e) {
      lastErr = e;
    }
    await sleep(stepMs);
  }
  if (lastErr) throw lastErr;
  throw new Error(`waitFor timed out after ${timeoutMs}ms`);
}

function makeEnv(homeDir) {
  const env = { ...process.env };
  delete env.REBOUND_MCP_HOME;
  delete env.EASY_MCP_HOME;
  delete env.REBOUND_MCP_DEBUG;
  delete env.EASY_MCP_DEBUG;
  return {
    ...env,
    HOME: homeDir,
    USERPROFILE: homeDir,
    XDG_DATA_HOME: homeDir,
    XDG_CONFIG_HOME: homeDir,
    LOCALAPPDATA: homeDir,
    EASY_MCP_TUNNEL: 'none',
    EASY_MCP_NO_TS_BOUNCE: '1',
    EASY_MCP_NO_UPDATE_CHECK: '1',
    EASY_MCP_NO_OS_NOTIFY: '1',
  };
}

async function startMcpServer(binPath, cwdDir, projectDir, homeDir, token) {
  const port = await freePort();
  const child = spawn(binPath, ['serve', projectDir, '--port', String(port), '--no-tunnel', '--no-open'], {
    cwd: cwdDir,
    env: { ...makeEnv(homeDir), EASY_MCP_TOKEN: token },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let out = '';
  child.stdout.on('data', d => { out += d.toString(); });
  child.stderr.on('data', d => { out += d.toString(); });
  const adminPath = path.join(homeDir, '.easy-mcp', `admin-${port}.json`);
  const admin = await waitFor(() => {
    if (child.exitCode !== null) throw new Error(`MCP server exited early (${child.exitCode}): ${out}`);
    if (!fs.existsSync(adminPath)) return null;
    try {
      const j = JSON.parse(fs.readFileSync(adminPath, 'utf8'));
      return j && j.admin ? j : null;
    } catch { return null; }
  }, 15000, 100);
  return { child, port, token, admin };
}

async function startUiServer(binPath, cwdDir, homeDir) {
  const port = await freePort();
  const child = spawn(binPath, ['ui', '--no-browser', '--port', String(port)], {
    cwd: cwdDir,
    env: makeEnv(homeDir),
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let out = '';
  child.stdout.on('data', d => { out += d.toString(); });
  child.stderr.on('data', d => { out += d.toString(); });
  const url = await waitFor(() => {
    if (child.exitCode !== null) throw new Error(`UI server exited early (${child.exitCode}): ${out}`);
    const m = out.match(/https?:\/\/127\.0\.0\.1:\d+\/?\?t=[0-9a-f]+/i);
    return m ? m[0] : null;
  }, 15000, 100);
  return { child, port, url };
}

async function callMcpTool(port, token, name, args) {
  const url = `http://127.0.0.1:${port}/mcp/${token}`;
  const initRes = await fetch(url, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Accept: 'application/json, text/event-stream' },
    body: JSON.stringify({
      jsonrpc: '2.0',
      id: 1,
      method: 'initialize',
      params: { protocolVersion: '2025-03-26', capabilities: {}, clientInfo: { name: 'qa-browser', version: '1.0' } },
    }),
  });
  const sid = initRes.headers.get('mcp-session-id') || '';
  const headers = { 'Content-Type': 'application/json', Accept: 'application/json, text/event-stream' };
  if (sid) headers['mcp-session-id'] = sid;
  const callRes = await fetch(url, {
    method: 'POST',
    headers,
    body: JSON.stringify({ jsonrpc: '2.0', id: 2, method: 'tools/call', params: { name, arguments: args } }),
  });
  if (!callRes.ok) throw new Error(`MCP tools/call ${name} failed: HTTP ${callRes.status}`);
  return callRes.text();
}

class CdpClient {
  constructor(wsUrl) {
    this.ws = new WebSocket(wsUrl);
    this.nextId = 1;
    this.pending = new Map();
    this.listeners = new Map();
    this.ready = new Promise((res, rej) => {
      this.ws.addEventListener('open', res, { once: true });
      this.ws.addEventListener('error', rej, { once: true });
    });
    this.ws.addEventListener('message', ev => {
      const msg = JSON.parse(String(ev.data));
      if (msg.id && this.pending.has(msg.id)) {
        const { resolve, reject } = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        if (msg.error) reject(new Error(`CDP ${msg.error.code}: ${msg.error.message}`));
        else resolve(msg.result);
      } else if (msg.method && this.listeners.has(msg.method)) {
        for (const fn of this.listeners.get(msg.method)) fn(msg.params || {});
      }
    });
  }
  on(method, fn) {
    if (!this.listeners.has(method)) this.listeners.set(method, []);
    this.listeners.get(method).push(fn);
  }
  send(method, params = {}) {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        if (this.pending.has(id)) {
          this.pending.delete(id);
          reject(new Error(`CDP timeout on ${method}`));
        }
      }, 15000 * PATIENCE);
      this.pending.set(id, {
        resolve: v => { clearTimeout(timer); resolve(v); },
        reject: e => { clearTimeout(timer); reject(e); },
      });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }
  async evalJson(expression) {
    const res = await this.send('Runtime.evaluate', {
      expression: `(async () => (${expression}))()`,
      awaitPromise: true,
      returnByValue: true,
    });
    if (res.exceptionDetails) {
      const desc = res.exceptionDetails.exception?.description || res.exceptionDetails.text || 'eval exception';
      throw new Error(desc);
    }
    return res.result ? res.result.value : undefined;
  }
  close() {
    try { this.ws.close(); } catch {}
  }
}

async function launchHeadlessBrowser(browserBin, profileDir) {
  const debugPort = await freePort();
  const extraArgs = process.platform === 'linux' ? ['--no-sandbox', '--disable-dev-shm-usage'] : [];
  const child = spawn(browserBin, [
    '--headless=new',
    '--disable-gpu',
    '--no-first-run',
    '--no-default-browser-check',
    '--disable-extensions',
    '--disable-background-networking',
    ...extraArgs,
    '--window-size=1280,860',
    `--remote-debugging-port=${debugPort}`,
    `--user-data-dir=${profileDir}`,
    'about:blank',
  ], { stdio: ['ignore', 'pipe', 'pipe'] });

  const pageTarget = await waitFor(async () => {
    const r = await fetch(`http://127.0.0.1:${debugPort}/json/list`);
    if (!r.ok) return null;
    const list = await r.json();
    return list.find(t => t.type === 'page' && t.webSocketDebuggerUrl) || null;
  }, 15000, 150);

  const cdp = new CdpClient(pageTarget.webSocketDebuggerUrl);
  await cdp.ready;
  return { child, cdp };
}

function killProc(p) {
  if (!p || p.exitCode !== null) return;
  try { p.kill('SIGKILL'); } catch {}
}

// ---- 8. One check per defect found by the 2026-12-31 interface audit, on a fresh page each time ----
// Runs inside the page: replaces api() by a recorder with optional fake routes, and drives real controls.
const OUTILS_PAGE = `window.QA = (() => {
  const vrai = window.api, routes = [], journal = [], toasts = [];
  window.api = (c, corps) => {
    journal.push({ c, corps: corps && JSON.parse(JSON.stringify(corps)) });
    const r = routes.find(x => x.re.test(c) && (!x.si || x.si(corps, c)));
    return r ? (async () => r.fn(corps, c, vrai))() : vrai(c, corps);
  };
  const toastVrai = window.toast;
  window.toast = (texte, erreur = false) => { toasts.push({ texte, erreur }); return toastVrai(texte, erreur); };
  const q = s => typeof s === 'string' ? document.querySelector(s) : s;
  const outils = {
    journal, toasts, q,
    on: (re, fn, si) => routes.unshift({ re, fn, si }),
    envois: (re, si = () => true) => journal.filter(j => j.corps && re.test(j.c) && si(j.corps)),
    pause: ms => new Promise(r => setTimeout(r, ms * ${PATIENCE})),
    att: async (cond, ms = 2500) => {
      const fin = Date.now() + ms * ${PATIENCE};
      for (;;) { const v = await cond(); if (v) return v; if (Date.now() > fin) return false; await new Promise(r => setTimeout(r, 25)); }
    },
    // Holds the next real answer of a route until the returned function is called.
    retenir: (re, si) => {
      let lache, vu = false, repondu = false;
      const porte = new Promise(r => { lache = r; });
      routes.unshift({ re, si: (corps, c) => !vu && (!si || si(corps, c)), fn: async (corps, c, v) => { vu = true; const r = await v(c, corps); repondu = true; await porte; return r; } });
      return { lacher: async () => { lache(); await outils.pause(60); }, parti: () => outils.att(() => vu), repondu: () => outils.att(() => repondu, 8000) };
    },
    // The end of an opening animation, however slow the computer is.
    pose: async el => { await outils.pause(80); return outils.att(() => !el.getAnimations().some(a => a.playState === 'running' || a.pending)); },
    figer: () => { for (const re of [/^mcp(\\?|$)/, /^scene(\\?|$)/, /^etat$/]) outils.on(re, () => new Promise(() => {})); },
    taper: (s, texte) => { const el = q(s); el.focus(); el.value = texte; el.dispatchEvent(new Event('input', { bubbles: true })); return el; },
    touche: (s, key, plus = {}) => q(s).dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...plus })),
    vers: async port => {
      const b = [...document.querySelectorAll('#instances-menu-pop .inst-menu-select')].find(x => x.textContent.includes(':' + port));
      if (!b) return false;
      b.click();
      return outils.att(() => instancePort === port);
    },
    confirme: () => !q('#bandeau-confirm').hidden,
    ok: () => { if (outils.confirme()) q('#btn-confirm-ok').click(); return outils.pause(250); },
    ide: async (chemin) => {
      if (!estModeIdeActif()) { q('#toggle-ide-mode').click(); await outils.att(() => estModeIdeActif()); }
      ouvrirFichierParChemin(chemin);
      await outils.att(() => fichierAffiche && fichierAffiche.chemin === chemin && (!q('#ide-editor-wrap').hidden || !q('#ide-switch-edit').hidden));
      if (q('#ide-editor-wrap').hidden) q('#ide-switch-edit').click();   // a changed file opens on its diff
      const ouvert = await outils.att(() => fichierAffiche && fichierAffiche.chemin === chemin && !q('#ide-editor-wrap').hidden && ideDrafts.get(chemin) && q('#ide-textarea').value === ideDrafts.get(chemin).text);
      if (!ouvert) throw new Error('the editor never opened ' + chemin);   // typing into a closed editor proves nothing
      return true;
    },
    multi: async () => { basculerVueMulti(true); return outils.att(() => vueMultiActive && multiTileEls.size >= 2); },
    // Contrast of a node's text on everything painted under it (WCAG ratio).
    contraste: el => {
      const lire = c => {
        const n = (c.match(/-?[\\d.]+(e-?\\d+)?%?/g) || []).map(x => parseFloat(x) / (x.endsWith('%') ? 100 : 1));
        if (/^color\\(srgb/.test(c)) return [n[0] * 255, n[1] * 255, n[2] * 255, n[3] ?? 1];
        return [n[0] || 0, n[1] || 0, n[2] || 0, n[3] ?? 1];
      };
      const sur = (h, b) => [0, 1, 2].map(i => h[i] * h[3] + b[i] * (1 - h[3]));
      const couches = [];
      for (let e = el; e; e = e.parentElement) couches.unshift(lire(getComputedStyle(e).backgroundColor));
      const fond = couches.reduce((b, c) => sur(c, b), [0, 0, 0]);
      const lum = c => { const [r, g, b] = c.map(v => { v /= 255; return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }); return 0.2126 * r + 0.7152 * g + 0.0722 * b; };
      const a = lum(sur(lire(getComputedStyle(el).color), fond)), b = lum(fond);
      return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
    },
  };
  return outils;
})(), true`;

async function controlesDefauts({ cdp, ok, ui, mcpA, mcpB, projA, projB, nouveauServeur }) {
  const seulement = process.env.REBOUND_QA_ONLY ? new RegExp(process.env.REBOUND_QA_ONLY) : null;
  const dans = (fn, ...args) => cdp.evalJson(`(${fn})(...${JSON.stringify(args)})`);
  const page = async (suffixe = `&instance=${mcpA.port}`, port = mcpA.port) => {
    // Chrome 159 never sends a navigation asked while the empty page is still settling: wait for it.
    await cdp.send('Page.navigate', { url: 'about:blank' });
    await waitFor(() => cdp.evalJson(`location.href === 'about:blank' && document.readyState === 'complete'`).catch(() => false), 5000, 20);
    await cdp.send('Page.navigate', { url: ui.url + suffixe });
    await waitFor(() => cdp.evalJson(`typeof instancesConnues !== 'undefined' && instancesConnues.length >= 2 && document.readyState === 'complete' && Object.keys(TEXTES.en || {}).length > 50`).catch(() => false), 10000, 40);
    await cdp.evalJson(OUTILS_PAGE);
    if (!port) return;
    await dans(async p => {
      if (typeof fermerGuide === 'function') fermerGuide(true);
      if (vueMultiActive) basculerVueMulti(false);
      ouvrirOnglet('studio');
      if (instancePort !== p) await QA.vers(p);
      return QA.att(() => sceneVue && dernierMcp && dernierMcp.port === p && racine && !sondeEnCours, 6000);
    }, port);
  };
  // `corps` returns true, or what it saw.
  const cas = async (nom, corps, { suffixe, port } = {}) => {
    if (seulement && !seulement.test(nom)) return;
    try {
      if (corps.length === 0 || suffixe !== undefined || port !== undefined) await page(suffixe, port); else await page();
      const vu = await corps();
      ok(`8. ${nom}`, vu === true, JSON.stringify(vu));
    } catch (e) { ok(`8. ${nom}`, false, e.message); }
  };
  const lire = (dossier, nom) => { try { return fs.readFileSync(path.join(dossier, nom), 'utf8'); } catch { return null; } };
  const ecrire = (dossier, nom, texte) => fs.writeFileSync(path.join(dossier, nom), texte);
  const poser = () => { for (const [d, n] of [[projA, 'A'], [projB, 'B']]) { ecrire(d, 'commun.txt', `texte de ${n}\n`); ecrire(d, 'autre.txt', `autre de ${n}\n`); } };

  await cas('#1 a confirmation asked on a project never acts on the next one', async () => {
    poser();
    const vu = await dans(async b => {
      const sel = '#ide-delete-file';
      await QA.ide('commun.txt');
      QA.q(sel).click();
      const demande = QA.confirme();
      await QA.vers(b);
      await QA.ok();
      const portee = async () => {
        reglagesProjet = instancesConnues.find(i => i.port !== b).dossier;
        await chargerConfig();
        await QA.att(() => QA.q('#btn-reset-all-projet'));
        QA.on(/^reglages$/, () => ({ ok: true, message: 'qa' }));
        QA.q('#btn-reset-all-projet').click();
        const pose = QA.confirme(), s = QA.q('#select-portee-reglages') || [...document.querySelectorAll('select')].find(x => [...x.options].some(o => o.value === instancesConnues.find(i => i.port === b).dossier));
        s.value = instancesConnues.find(i => i.port === b).dossier;
        s.dispatchEvent(new Event('change', { bubbles: true }));
        await QA.pause(150);
        await QA.ok();
        return { pose, faux: QA.envois(/^reglages$/, c => c._resetAll && c._project === instancesConnues.find(i => i.port === b).dossier).length };
      };
      return { demande, surB: QA.envois(/^studio-file-op$/, c => c.port === b).length, reglages: await portee() };
    }, mcpB.port);
    const fichierB = lire(projB, 'commun.txt');
    return (vu.demande && vu.surB === 0 && fichierB !== null && vu.reglages.pose && vu.reglages.faux === 0) || { ...vu, fichierB };
  });

  await cas('#2 a stopped project stays on screen as stopped and nothing is written into another one', async () => {
    const c = await nouveauServeur();
    ecrire(c.dossier, 'seul-c.txt', 'texte de C\n');
    try {
      await page(`&instance=${c.port}`, c.port);
      const ouvert = await dans(async () => {
        const pret = await QA.ide('seul-c.txt');
        QA.taper('#ide-textarea', 'brouillon de C\n');
        return pret;
      });
      killProc(c.child);
      await new Promise(r => c.child.once('exit', r));
      const vu = await dans(async p => {
        await QA.att(() => document.body.dataset.mcp === 'non' || instancePort !== p, 9000);
        QA.q('#ide-save-btn').click();
        await QA.pause(500);
        return { port: instancePort === p, texte: QA.q('#ide-textarea').value, ecrits: QA.envois(/^studio-write$/, x => x.port !== p).length, erreur: QA.toasts.some(x => x.erreur) };
      }, c.port);
      const ailleurs = [lire(projA, 'seul-c.txt'), lire(projB, 'seul-c.txt')];
      return (ouvert && vu.port && vu.texte === 'brouillon de C\n' && vu.ecrits === 0 && vu.erreur && ailleurs.every(x => x === null)) || { ouvert, ...vu, ailleurs };
    } finally { killProc(c.child); }
  });

  await cas('#3 #15 answers asked for the previous project are ignored, events are never doubled', async () => {
    const choix = await dans(async b => {
      await QA.att(() => !sondeEnCours);
      const r = QA.retenir(/^mcp(\?|$)/);
      sonder();
      await r.parti();
      await QA.vers(b);
      await r.lacher();
      await QA.pause(200);
      const garde = instancePort === b;
      return { garde, memoire: localStorage.getItem('instance_port') === String(b) };
    }, mcpB.port);
    await page();
    const scene = await dans(async b => {
      const depuis = sceneDepuis;
      let n = 0;
      attente.push = function (...x) { n += x.length; return Array.prototype.push.apply(this, x); };
      QA.on(/^scene(\?|$)/, () => ({ seq: depuis + 1, evenements: [{ seq: depuis + 1, type: 'lu', chemin: 'commun.txt', outil: 'qa', contenu: 'x' }] }), (_, c) => c.includes('depuis=' + depuis + '&'));
      await Promise.all([sonderScene(), sonderScene()]);
      const doubles = n;
      let lache;
      QA.on(/^scene(\?|$)/, () => new Promise(r => { lache = () => r({ seq: 999, evenements: [{ seq: 999, type: 'lu', chemin: 'secret-de-a.txt', outil: 'qa', contenu: 'x' }] }); }), () => !lache);
      sonderScene();
      await QA.att(() => lache);
      await QA.vers(b);
      lache();
      await QA.pause(300);
      return { doubles, tardif: fichiersTouches.has('secret-de-a.txt') || attente.some(e => e.chemin === 'secret-de-a.txt'), depuis: sceneDepuis === 999 };
    }, mcpB.port);
    return (choix.garde && choix.memoire && scene.doubles === 1 && !scene.tardif && !scene.depuis) || { choix, scene };
  });

  await cas('#4 the text an agent just wrote is never overwritten without a word', async () => {
    ecrire(projA, 'agent.txt', 'ligne un\n');
    await page();
    await dans(async () => { await QA.ide('agent.txt'); QA.q('#ide-textarea').click(); QA.q('#ide-textarea').focus(); suivreDirect = false; return true; });
    await callMcpTool(mcpA.port, mcpA.token, 'write_file', { path: 'agent.txt', content: 'ligne un\nligne de l agent\n' });
    await dans(async () => {
      await QA.att(() => (fichiersTouches.get('agent.txt')?.apres || '').includes('agent'), 6000);
      await QA.pause(400);
      QA.q('#ide-textarea').focus();
      return true;
    });
    await cdp.send('Input.insertText', { text: 'frappe ' });
    await dans(async () => { QA.q('#ide-save-btn').click(); await QA.pause(500); return true; });
    const propre = lire(projA, 'agent.txt');
    await page();
    await dans(async () => { await QA.ide('agent.txt'); QA.taper('#ide-textarea', 'ma version\n'); return true; });
    await callMcpTool(mcpA.port, mcpA.token, 'write_file', { path: 'agent.txt', content: 'seconde version de l agent\n' });
    const conflit = await dans(async () => {
      const barre = await QA.att(() => !QA.q('#ide-conflict-bar').hidden, 6000);
      QA.q('#ide-save-btn').click();
      await QA.pause(400);
      return { barre, texte: QA.q('#ide-textarea').value };
    });
    const disque = lire(projA, 'agent.txt');
    return (propre.includes('ligne de l agent') && propre.includes('frappe') && conflit.barre && conflit.texte === 'ma version\n' && disque === 'seconde version de l agent\n') || { propre, conflit, disque };
  });

  await cas('#4b text typed right after a double click on Edit is not wiped by the second load', async () => {
    ecrire(projA, 'double.txt', 'ligne un\n');
    await page();
    // Shown as changes from the start: followed live as text, the file would already be loaded.
    await dans(async () => {
      if (!estModeIdeActif()) { QA.q('#toggle-ide-mode').click(); await QA.att(() => estModeIdeActif()); }
      modeEditeur = 'diff';
      return true;
    });
    await callMcpTool(mcpA.port, mcpA.token, 'write_file', { path: 'double.txt', content: 'ligne un\nligne de l agent\n' });
    return dans(async () => {
      await QA.att(() => (fichiersTouches.get('double.txt')?.ops || []).length, 6000);
      ouvrirFichierParChemin('double.txt');
      await QA.att(() => fichierAffiche?.chemin === 'double.txt' && !QA.q('#ide-switch-edit').hidden);
      let demandes = 0;
      const lent = QA.retenir(/^scene-file.*raw=1/, () => ++demandes === 2);
      QA.q('#ide-switch-edit').click();
      QA.q('#ide-switch-edit').click();
      const ouvert = await QA.att(() => ideDrafts.get('double.txt') && !QA.q('#ide-editor-wrap').hidden);
      const deux = await lent.parti();
      QA.taper('#ide-textarea', 'ma frappe\n');
      await lent.lacher();
      await QA.pause(200);
      const vu = { ouvert: !!ouvert, deux, texte: QA.q('#ide-textarea').value, garde: ideDrafts.get('double.txt').text, sale: ideDrafts.get('double.txt').dirty };
      return (vu.ouvert && vu.deux && vu.texte === 'ma frappe\n' && vu.garde === 'ma frappe\n' && vu.sale) || vu;
    });
  });

  await cas('#5 #16 a draft stays with its file: confirm after a tab change, rename, typing during a save', async () => {
    poser();
    const vu = await dans(async () => {
      await QA.ide('commun.txt');
      QA.taper('#ide-textarea', 'frappe sur commun');
      QA.q('#ide-revert-btn').click();
      await QA.ide('autre.txt');
      await QA.ok();
      const revert = QA.q('#ide-textarea').value;
      QA.taper('#ide-textarea', 'a renommer');
      window.prompt = () => 'renomme.txt';
      QA.q('#ide-rename-file').click();
      await QA.att(() => fichierAffiche && fichierAffiche.chemin === 'renomme.txt' && !QA.q('#ide-editor-wrap').hidden);
      await QA.pause(200);
      const renomme = QA.q('#ide-textarea').value;
      const r = QA.retenir(/^studio-write$/);
      QA.q('#ide-save-btn').click();
      await r.parti();
      QA.taper('#ide-textarea', 'a renommer et la suite');
      await r.lacher();
      await QA.att(() => !QA.q('#ide-save-btn').disabled);
      return { revert, renomme, suite: ideDrafts.get('renomme.txt')?.text, sale: !!ideDrafts.get('renomme.txt')?.dirty };
    });
    return (vu.revert === 'autre de A\n' && vu.renomme === 'a renommer' && vu.suite === 'a renommer et la suite' && vu.sale) || vu;
  });

  await cas('#6 unsaved typing is never dropped silently: tab close, project change, page leave', async () => {
    poser();
    const vu = await dans(async (a, b) => {
      await QA.ide('commun.txt');
      QA.taper('#ide-textarea', 'non enregistre');
      const onglet = [...document.querySelectorAll('.ed-tab')].find(x => x.title.includes('commun.txt'));
      onglet.querySelector('.ed-tab-close').click();
      const question = QA.confirme();
      QA.q('#btn-confirm-cancel').click();
      const garde = ideDrafts.get('commun.txt')?.text;
      await QA.vers(b);
      const chezB = ideDrafts.size;
      const depart = new Event('beforeunload', { cancelable: true });
      dispatchEvent(depart);
      await QA.vers(a);
      await QA.ide('commun.txt');
      return { question, garde, chezB, depart: depart.defaultPrevented, retour: QA.q('#ide-textarea').value };
    }, mcpA.port, mcpB.port);
    return (vu.question && vu.garde === 'non enregistre' && vu.chezB === 0 && vu.depart && vu.retour === 'non enregistre') || vu;
  });

  await cas('#7 dragging a tile or selected text is not a project folder dropped from outside', async () => {
    const vu = await dans(async () => {
      await QA.multi();
      const [x, y] = [...document.querySelectorAll('.multi-tile')], dt = new DataTransfer();
      const ev = (el, type) => { const e = new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: dt }); el.dispatchEvent(e); return e; };
      const source = x.querySelector('[draggable="true"]') || x;
      ev(source, 'dragstart'); ev(y, 'dragenter');
      const voile = !QA.q('#drop-overlay').hidden;
      ev(y, 'dragover'); ev(y, 'drop'); ev(source, 'dragend');
      await QA.pause(150);
      const tuile = { onglet: ongletActuel, dossier: QA.q('#perm-dos').value };
      ouvrirOnglet('studio');
      const champ = QA.q('#ide-textarea');
      dt.setData('text/plain', 'un bout de texte');
      ev(champ, 'dragstart');
      const depot = ev(champ, 'drop').defaultPrevented;
      ev(champ, 'dragend');
      return { voile, tuile, depot, onglet: ongletActuel, dossier: QA.q('#perm-dos').value };
    });
    return (!vu.voile && vu.tuile.onglet === 'studio' && vu.tuile.dossier === '' && !vu.depot && vu.onglet === 'studio' && vu.dossier === '') || vu;
  });

  await cas('#8 the Multi "undo all" button counts changes, not files', async () => {
    for (const [p, c] of [['trois.txt', '1'], ['trois.txt', '2'], ['un.txt', '1']]) await callMcpTool(mcpA.port, mcpA.token, 'write_file', { path: p, content: c + '\n' });
    await page();
    const vu = await dans(async a => {
      await QA.multi();
      await QA.att(() => multiStates.get(a)?.mcp?.changements?.length && !multiTileEls.get(a).bUndoAll.hidden);
      await QA.pause(300);
      const m = multiStates.get(a).mcp;
      return { attendu: Number.isFinite(m.changementsActifs) ? m.changementsActifs : m.changements.filter(c => !c.annule).length, dit: Number(multiTileEls.get(a).bUndoAll.dataset.count) };
    }, mcpA.port);
    return (vu.attendu >= 3 && vu.dit === vu.attendu) || vu;
  });

  await cas('#9 #34 a screenshot is really shown, and its activity line opens it', async () => dans(async () => {
    const png = Uint8Array.from(atob('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=='), c => c.charCodeAt(0));
    const vrai = window.fetch;
    window.fetch = (u, o) => String(u).includes('scene-capture')
      ? Promise.resolve(o && o.headers && o.headers['X-Token'] ? new Response(png, { headers: { 'Content-Type': 'image/png' } }) : new Response('', { status: 401 }))
      : vrai(u, o);
    QA.figer();
    await jouerExtEvent({ type: 'ext', server: 'qa', tool: 'shot', ok: true, capture: 'qa.png', sessionId: '' }, true);
    ongletInspecteur = 'activite'; majDispositionStudio();
    apercuCapture = null;
    QA.q('#fil-liste .fil-item.cliquable').click();
    const img = QA.q('#apercu-capture-img');
    const vue = await QA.att(() => img.naturalWidth > 0);
    return (vue && ongletInspecteur === 'apercu' && !QA.q('#apercu-capture-wrap').hidden) || { vue: !!vue, ongletInspecteur };
  }));

  await cas('#10 the Doctor widget opens the diagnosis and keeps polling', async () => {
    await page('&embed=1&widget=doctor', 0);
    return dans(async () => {
      const ouvert = await QA.att(() => !QA.q('#modal-doctor').hidden, 4000);
      return (!!ouvert && QA.q('#connexion').hidden) || { ouvert, connexion: !QA.q('#connexion').hidden };
    });
  });

  await cas('#11 a hidden icon button is hidden', async () => dans(async () => {
    if (estModeIdeActif()) { QA.q('#toggle-ide-mode').click(); await QA.pause(100); }
    const vus = ['#ide-new-file', '#ide-rename-file', '#ide-delete-file', '#ide-revert-btn', '#apercu-ouvrir'].filter(s => QA.q(s).hidden && getComputedStyle(QA.q(s)).display !== 'none');
    return vus.length === 0 || vus;
  }));
  await cas('#15b a file opened before the scene of the project arrives stays on screen', async () => {
    poser();
    await callMcpTool(mcpA.port, mcpA.token, 'write_file', { path: 'dernier.txt', content: 'x\n' });
    await page();
    return dans(async (a, b) => {
      ouvrirOnglet('studio');
      await QA.vers(b);
      let lache;
      const porte = new Promise(r => { lache = r; });
      QA.on(/^scene(\?|$)/, async (_, c, v) => { const r = await v(c); await porte; return r; });
      await QA.vers(a);
      await QA.ide('commun.txt');
      const avant = sceneVue;
      lache();
      await QA.att(() => fichiersTouches.has('dernier.txt'), 6000);
      await QA.pause(300);
      const vu = { avant, recu: fichiersTouches.has('dernier.txt'), affiche: fichierAffiche?.chemin };
      return (!vu.avant && vu.recu && vu.affiche === 'commun.txt') || vu;
    }, mcpA.port, mcpB.port);
  });

  await cas('#64 typing during a save is kept and stays marked unsaved', async () => {
    poser();
    const vu = await dans(async () => {
      await QA.ide('commun.txt');
      QA.taper('#ide-textarea', 'debut');
      const r = QA.retenir(/^studio-write$/);
      QA.q('#ide-save-btn').click();
      await r.parti();
      QA.taper('#ide-textarea', 'debut et suite');
      await r.lacher();
      await QA.pause(200);
      return ideDrafts.get('commun.txt');
    });
    return (vu.text === 'debut et suite' && vu.dirty === true) || vu;
  });

  await cas('#17 a refused or lost access answer is said and the buttons come back', async () => dans(async () => {
    QA.figer();
    const demande = id => ({ id, status: 'pending', kind: 'path', target: 'D:/qa/' + id, reason: '' });
    const essai = async (demandes, fn) => {
      QA.on(/^access-decide$/, fn);
      QA.toasts.length = 0;
      afficherDemandesAcces(demandes);
      const b = QA.q('#bandeau-acces button');
      b.click();
      const dit = await QA.att(() => QA.toasts.some(x => x.erreur && x.texte.includes('qa-refus')), 1500);
      return !!dit && !b.disabled;
    };
    const vu = {
      refus: await essai([demande('r1')], () => ({ ok: false, message: 'qa-refus' })),
      perdu: await essai([demande('r2')], () => { throw new Error('qa-refus'); }),
      lot: await essai([demande('r3'), demande('r4')], () => ({ ok: false, message: 'qa-refus' })),
    };
    return (vu.refus && vu.perdu && vu.lot) || vu;
  }));

  await cas('#18 #19 the engine tested, offered and set up is the one of the project', async () => dans(async a => {
    const dossier = instancesConnues.find(i => i.port === a).dossier;
    QA.on(/./, () => ({ ok: true, message: 'qa' }), corps => !!corps);
    QA.on(/^config/, (_, c) => ({ champs: [{ k: 'bac:moteur', valeur: c.includes('project=') ? 'podman' : 'docker' }] }));
    configuredSandboxEngine = 'docker';
    envInfo = { podmanRunning: true, podmanInstalled: true, recommendedEngine: 'podman', engines: [] };
    await lancerBacAvecSecurite(dossier, null);
    const bloque = !QA.q('#modal-sans-bac').hidden;
    chargerConfig = async () => {}; chargerEnv = async () => {};
    QA.on(/^reglages$/, () => ({ ok: false, erreurs: ['qa-refus'] }));
    QA.toasts.length = 0; QA.journal.length = 0;
    reglagesProjet = dossier;
    await installerWslDepuisUi(document.createElement('button'), dossier);
    const envoi = QA.envois(/^reglages$/)[0]?.corps;
    return (!bloque && envoi?._project === dossier && configuredSandboxEngine === 'docker' && QA.toasts.some(x => x.erreur && x.texte.includes('qa-refus'))) || { bloque, envoi, configuredSandboxEngine, toasts: QA.toasts };
  }, mcpA.port));

  await cas('#20 "inherit" and "copy" ask before wiping the settings of a project', async () => dans(async (a, b) => {
    const [da, db] = [a, b].map(p => instancesConnues.find(i => i.port === p).dossier);
    ouvrirOnglet('reglages');
    reglagesProjet = da;
    await chargerConfig();
    QA.on(/^reglages$/, () => ({ ok: true, message: 'qa' }));
    QA.q('[data-preset="inherit"]').click();
    const herite = QA.confirme() && QA.envois(/^reglages$/).length === 0;
    if (QA.confirme()) QA.q('#btn-confirm-cancel').click();
    const s = QA.q('#select-clone-projet');
    if (![...s.options].some(o => o.value === db)) s.append(new Option('qa', db));
    s.value = db;
    QA.journal.length = 0;
    QA.q('#btn-clone-projet').disabled = false;
    QA.q('#btn-clone-projet').click();
    const copie = QA.confirme() && QA.envois(/^reglages$/).length === 0;
    await QA.ok();
    const envoi = QA.envois(/^reglages$/)[0]?.corps;
    return (herite && copie && envoi?._project === da && envoi?._cloneFrom === db) || { herite, copie, envoi };
  }, mcpA.port, mcpB.port));

  await cas('#21 #22 #23 #68 #69 #70 #71 Integrate never saves guessed values and says its failures', async () => dans(async (a, b) => {
    const cat = async rang => { const x = await QA.att(() => document.querySelectorAll('#integrer-blocs .integrer-cat-btn')[rang], 4000); x.click(); await QA.pause(80); };
    const boutons = re => [...document.querySelectorAll('#integrer-blocs button')].filter(x => re.test(x.textContent.trim()) && !x.disabled);
    const refaire = async () => { await rendrePanneauIntegrer(); await QA.pause(60); };
    langue = 'en'; appliquerTextes();
    const vu = {};
    const actions = nom => QA.envois(/^action$/, c => c.nom === nom);
    QA.on(/^action$/, () => ({ ok: true, message: 'qa' }));
    // 21: failed read
    let panne = true;
    QA.on(/^snippets/, () => { throw new Error('qa-panne'); }, () => panne);
    ouvrirOnglet('integrer'); await refaire(); await cat(3);
    for (const x of boutons(/^(save|generate|rotate|revoke)/i)) x.click();
    await QA.pause(80);
    vu.lectureRatee = actions('sauver-embed-config').length + actions('generer-jeton-lecture').length === 0 && QA.q('#integrer-blocs').textContent.includes('qa-panne');
    panne = false;
    // 68: only the field that was changed goes out
    QA.on(/^snippets/, async (_, c, v) => ({ ...await v(c), embedOrigins: 'https://ligne-de-commande.example' }));
    await refaire(); await cat(3);
    for (const d of document.querySelectorAll('#integrer-blocs details')) d.open = true;
    const port = QA.q('#integrer-blocs .integrer-net-grid input[type="number"]');
    port.value = '9555';
    boutons(/^save/i)[0].click();
    await QA.pause(80);
    const corps = actions('sauver-embed-config').at(-1)?.corps;
    vu.reseau = corps?.port === 9555 && !('embedOrigins' in corps);
    // 70: a removed project leaves the generated code
    let projets = [{ slug: 'qa-retire', name: 'qa-retire', dossier: 'D:/qa-retire', port: 0 }];
    QA.on(/^snippets/, async (_, c, v) => { const r = await v(c); return projets ? { ...r, projects: projets } : r; });
    await refaire(); await cat(2);
    const choix = [...document.querySelectorAll('#integrer-blocs select')].find(s => [...s.options].some(o => o.value === 'qa-retire'));
    choix.value = 'qa-retire'; choix.dispatchEvent(new Event('change', { bubbles: true }));
    await QA.pause(80);
    const avant = QA.q('#integrer-blocs').textContent.includes('qa-retire');
    projets = [];
    await refaire(); await cat(2);
    vu.retire = avant && !QA.q('#integrer-blocs').textContent.includes('qa-retire');
    projets = null;
    // 22: no preference leaves before the real state is known; 23: a failure is said
    let lache;
    QA.on(/^aistudio\/status/, async (_, c, v) => { await new Promise(r => { lache = r; }); return v(c); }, () => !lache);
    await refaire(); await cat(1);
    for (const x of document.querySelectorAll('#integrer-blocs .ais-sw-chip input, #integrer-blocs .ais-mode-card')) x.click();
    await QA.pause(700);
    vu.avantEtat = actions('aistudio-prefs').length === 0;
    lache?.();
    await QA.pause(500);
    QA.on(/^action$/, () => { throw new Error('qa-refus'); });
    QA.toasts.length = 0;
    const mode = await QA.att(() => [...document.querySelectorAll('#integrer-blocs .ais-mode-card')].find(x => !x.disabled), 3000);
    mode?.click();
    await QA.pause(700);
    vu.echecDit = QA.toasts.some(x => x.erreur && x.texte.includes('qa-refus'));
    // 71: the swarm gets the full path
    for (const d of document.querySelectorAll('#integrer-blocs details')) d.open = true;
    QA.q('.aistudio-swarm-ta').value = 'une tache';
    [...QA.q('.aistudio-swarm-ta').parentElement.querySelectorAll('button')][0].click();
    await QA.pause(80);
    const essaim = actions('aistudio-swarm-spawn')[0]?.corps.project || '';
    vu.essaim = /[\\/]/.test(essaim);
    // 69: the chosen project is gone, the panel shows one that runs
    const sel = QA.q('#integrer-blocs .integrer-proj-switch select');
    sel.value = String(b); sel.dispatchEvent(new Event('change', { bubbles: true }));
    await QA.pause(400);
    const c = instancesConnues.find(i => i.port === b);
    dernierMcp = { ...dernierMcp, instances: dernierMcp.instances.filter(i => i.port !== b) };
    QA.on(/^snippets/, async (_, c, v) => { const r = await v(c); return { ...r, projects: r.projects.filter(p => Number(p.port) !== b) }; });
    QA.journal.length = 0;
    await refaire();
    await QA.pause(300);
    const demandes = QA.journal.filter(j => /^snippets/.test(j.c)).map(j => j.c);
    vu.portMort = demandes.length > 0 && !demandes.at(-1).includes(String(b));
    return Object.values(vu).every(Boolean) || { ...vu, corps, essaim, demandes, mort: !!c };
  }, mcpA.port, mcpB.port));

  await cas('#24 #49 #50 #57 a failed action never looks like a success', async () => dans(async () => {
    QA.figer();
    const vu = {}, erreurs = () => QA.toasts.filter(x => x.erreur).length, succes = () => QA.toasts.filter(x => !x.erreur).length;
    const essai = async (nom, fn) => { QA.toasts.length = 0; await fn(); await QA.att(() => QA.toasts.length, 800); await QA.pause(60); vu[nom] = erreurs() > 0 && succes() === 0; };
    notifsActives = true;
    QA.on(/^notify$/, () => { throw new Error('qa'); });
    QA.on(/^debug$/, () => { throw new Error('qa'); });
    await essai('notification', () => QA.q('#btn-test-notif').click());
    await essai('journal', async () => { QA.q('#debug-clear').click(); await QA.ok(); });
    const c = QA.q('#debug-toggle'), avant = c.checked;
    await essai('debug', () => c.click());
    vu.debugRendu = c.checked === avant;
    QA.on(/^scene-file/, () => ({ ok: true, texte: null }));
    fichierAffiche = { chemin: 'gros.txt', existe: true, avant: null, apres: null };
    QA.q('#ed-copier').disabled = false;
    await essai('copie', () => QA.q('#ed-copier').click());
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: () => Promise.reject(new Error('qa')) } });
    const plan = { title: 'qa', totalSteps: 1, doneSteps: 0, steps: [{ id: '1', title: 'pas', status: 'pending' }] };
    majPlanStudio(plan);
    rendrePopoverPlan(plan);
    await essai('plan', () => QA.q('#plan-copy-md').click());
    QA.on(/^sessions-saved/, () => ({ ok: false, error: 'qa-panne' }));
    await chargerListeSessionsArchive();
    vu.seances = document.body.textContent.includes('qa-panne');
    return Object.values(vu).every(Boolean) || vu;
  }));

  await cas('#25b a settings section opened during a save stays open, with the cursor in it', async () => dans(async a => {
    ouvrirOnglet('reglages');
    reglagesProjet = instancesConnues.find(i => i.port === a).dossier;
    await chargerConfig();
    [...document.querySelectorAll('#reglages-niveau-switch button')].at(-1).click();
    await QA.pause(80);
    for (const d of document.querySelectorAll('#formulaire details')) d.open = true;
    const champ = [...document.querySelectorAll('#formulaire details input[type="number"]')].find(x => x.id && x.checkVisibility());
    const section = () => document.getElementById(champ.id).closest('details');
    section().open = false;
    await QA.pause(250);
    const r = QA.retenir(/^config/);
    const relu = chargerConfig();
    await r.parti();
    await QA.pause(150);
    section().open = true;
    QA.taper(document.getElementById(champ.id), '77');
    await QA.pause(60);
    await r.lacher();
    await relu;
    await QA.pause(60);
    const vu = { ouverte: section().open, curseur: document.activeElement?.id === champ.id };
    champsEnCoursEdition.clear();
    return Object.values(vu).every(Boolean) || vu;
  }, mcpA.port));

  await cas('#25d each settings section is remembered as it was left, not as the last one', async () => dans(async () => {
    ouvrirOnglet('reglages');
    reglagesProjet = '';
    await chargerConfig();
    await QA.pause(80);
    const etats = () => [...document.querySelectorAll('#formulaire details.groupe-reglages')].map(d => d.open);
    for (const reste of [0, 1]) {   // both ways: the last section is open, then folded
      const voulu = etats().map((_, i) => i % 2 === reste);
      document.querySelectorAll('#formulaire details.groupe-reglages').forEach((d, i) => { d.open = voulu[i]; });
      await QA.pause(300);
      await chargerConfig();
      await QA.pause(60);
      const vu = etats();
      if (vu.length < 3 || vu.join() !== voulu.join()) return { vu, voulu };
    }
    return true;
  }));

  await cas('#25e a choice made while the settings are read back stays, and two quick ones are saved in their order', async () => dans(async () => {
    ouvrirOnglet('studio');
    await QA.pause(200);
    const etat = () => ({ ide: estModeIdeActif(), arbre: voirArbre, favoris: favorisDossiers.join(), sons: notifsActives });
    const favoris = favorisDossiers.slice(), avant = etat();
    // Read before the choice, received after it.
    const lent = QA.retenir(/^config/), lu = chargerConfig();
    await lent.parti();
    QA.q('#toggle-ide-mode').click();
    voirArbre = !voirArbre; sauverPrefs({ showTree: voirArbre });
    notifsActives = !notifsActives; sauverPrefs({ notifSound: notifsActives });
    favorisDossiers = [...favoris, 'C:/qa-favori']; garderPreference('favoris', { favoris: favorisDossiers });
    const voulu = etat();
    await QA.pause(300);   // all saved by now
    await lent.lacher(); await lu;
    const garde = etat();
    // The first save is slow to leave: the second must not pass it.
    let envois = 0;
    QA.on(/^prefs$/, async (corps, c, vrai) => { if (++envois === 1) await QA.pause(300); return vrai(c, corps); });
    QA.q('#toggle-ide-mode').click();
    QA.q('#toggle-ide-mode').click();
    await QA.pause(700);
    const { prefs } = await api('config');
    const dernier = { ecran: estModeIdeActif(), serveur: prefs.studioIdeMode };
    if (estModeIdeActif() !== avant.ide) QA.q('#toggle-ide-mode').click();
    voirArbre = avant.arbre; notifsActives = avant.sons; favorisDossiers = favoris;
    sauverPrefs({ showTree: voirArbre, notifSound: notifsActives });
    await garderPreference('favoris', { favoris });
    await QA.pause(300);
    const change = Object.keys(avant).every(k => avant[k] !== voulu[k]);
    return (change && JSON.stringify(garde) === JSON.stringify(voulu) && dernier.serveur === dernier.ecran) || { avant, voulu, garde, dernier };
  }));

  await cas('#25f a choice still waiting to be saved leaves with the page', async () => {
    const voulu = await dans(async () => {
      QA.on(/^prefs$/, () => new Promise(() => {}));   // the first save is still on its way when the page goes
      voirArbre = !voirArbre; sauverPrefs({ showTree: voirArbre });
      voirTerminal = !voirTerminal; sauverPrefs({ showTerminal: voirTerminal });
      return voirTerminal;
    });
    await page();
    return dans(async v => {
      const debut = performance.now(), arrive = await QA.att(async () => (await api('config')).prefs.showTerminal === v, 3000);
      const vu = { arrive, ms: Math.round(performance.now() - debut), voulu: v, serveur: (await api('config')).prefs };
      sauverPrefs({ showTree: true, showTerminal: true });
      await QA.pause(200);
      return vu.arrive || vu;
    }, voulu);
  });

  await cas('#22b in the browser panel, the answer to a first choice never undoes the second one', async () => dans(async () => {
    ouvrirOnglet('integrer');
    await QA.att(() => document.querySelectorAll('#integrer-blocs .integrer-cat-btn').length > 1, 6000);
    document.querySelectorAll('#integrer-blocs .integrer-cat-btn')[1].click();
    const bouton = v => QA.q('#integrer-blocs [data-turns-preset="' + v + '"]');
    const pret = await QA.att(() => bouton(50) && !bouton(50).disabled, 8000);
    const choisi = () => document.querySelector('#integrer-blocs [data-turns-preset][aria-pressed="true"]')?.dataset.turnsPreset;
    const reglage = corps => corps?.nom === 'aistudio-prefs';
    // The first answer comes back after the second click; the second save is held meanwhile.
    const premier = QA.retenir(/^action$/, reglage);
    bouton(50).click();
    await premier.repondu();
    const second = QA.retenir(/^action$/, reglage);
    bouton(0).click();
    await premier.lacher();
    await QA.pause(150);
    const pendant = choisi();
    await second.parti(); await second.lacher();
    await QA.pause(300);
    const vu = { pret: !!pret, pendant, fin: choisi(), serveur: (await api('aistudio/status')).bridgeSettings.maxConsecutiveTurns };
    return (vu.pret && vu.pendant === '0' && vu.fin === '0' && vu.serveur === 0) || vu;
  }));

  await cas('#25c sections folded by default stay folded, and drawing the page saves nothing', async () => dans(async () => {
    ouvrirOnglet('reglages');
    reglagesProjet = '';
    QA.on(/^config/, async (corps, c, vrai) => { const v = await vrai(c, corps); if (v.prefs) delete v.prefs.collapsedSections; return v; });
    sectionsRepliees = null;
    QA.journal.length = 0;
    for (let i = 0; i < 2; i++) { await chargerConfig(); await QA.pause(150); }
    const avancees = [...document.querySelectorAll('#formulaire details')].filter(d => ['cfg.group.rules', 'cfg.group.auto'].includes(d.dataset.groupeCle));
    const vu = { trouvees: avancees.length > 0, repliees: avancees.every(d => !d.open), envois: QA.envois(/^prefs$/, x => x.collapsedSections).length };
    return (vu.trouvees && vu.repliees && !vu.envois) || vu;
  }));

  await cas('#25 #26 #76 project settings: typing in the next field survives, a removed folder is really removed', async () => dans(async a => {
    ouvrirOnglet('reglages');
    reglagesProjet = instancesConnues.find(i => i.port === a).dossier;
    await chargerConfig();
    [...document.querySelectorAll('#reglages-niveau-switch button')].at(-1).click();
    await QA.pause(80);
    for (const d of document.querySelectorAll('#formulaire details')) d.open = true;
    const champs = [...document.querySelectorAll('#formulaire .ligne input[type="number"], #formulaire .ligne input[type="text"]')].filter(x => x.id && !x.closest('.dossiers-map-wrap') && x.checkVisibility() && !x.disabled);
    const [x, y] = champs, ids = [x.id, y.id];
    QA.on(/^reglages$/, () => ({ ok: true, message: 'qa' }));
    const r = QA.retenir(/^config/);
    x.focus(); x.value = x.type === 'number' ? '77' : 'qa';
    x.dispatchEvent(new Event('input', { bubbles: true })); x.dispatchEvent(new Event('change', { bubbles: true }));
    QA.taper(y, y.type === 'number' ? '88' : 'qa-suite');
    const tape = y.value;
    await r.parti();
    await r.lacher();
    await QA.pause(300);
    const apres = document.getElementById(ids[1]);
    const vu = { valeur: apres.value === tape, focus: document.activeElement?.id === ids[1] };
    const ligne = Object.assign(document.createElement('div'), { className: 'ligne' });
    ligne.append(Object.assign(document.createElement('p'), { className: 'erreur-champ' }));
    ligne.append(construireListeDossiersMap({ k: 'easy:qa', type: 'dossiers', valeur: JSON.stringify({ un: 'D:/un', deux: 'D:/deux' }) }, ligne));
    document.body.append(ligne);
    QA.on(/^reglages$/, () => ({ ok: true, message: 'qa' }));
    QA.journal.length = 0;
    ligne.querySelector('.btn-ajout-dossier').click();
    const partielle = ligne.querySelectorAll('.input-alias')[2];
    partielle.focus(); partielle.value = 'trois';
    vu.bord = getComputedStyle(partielle.closest('.alias-wrap')).borderTopStyle === 'solid';
    ligne.querySelector('.btn-suppr-dossier').click();
    await QA.pause(150);
    const envoi = QA.envois(/^reglages$/).at(-1)?.corps['easy:qa'];
    vu.retrait = envoi === JSON.stringify({ deux: 'D:/deux' });
    return Object.values(vu).every(Boolean) || { ...vu, ids, envoi };
  }, mcpA.port));

  await cas('#27 #45 a take whose upload fails is saved as a file, and a missed poll does not freeze the progress', async () => dans(async () => {
    QA.figer();
    const vrai = window.fetch, fichiers = [];
    window.fetch = (u, o) => /api\/film/.test(String(u)) && o && o.method === 'POST' ? Promise.resolve(new Response('{"erreur":"disque plein"}', { status: 500 })) : vrai(u, o);
    HTMLAnchorElement.prototype.click = function () { fichiers.push(this.download); };
    await envoyerPriseServeur(new Blob(['qa'], { type: 'video/webm' }), 'webm', 1000);
    let n = 0;
    clearTimeout(recordingsPollTimer); recordingsPollTimer = null;
    recordingsList = [{ id: 'qa', status: 'encoding', progress: 10 }];
    const actif = estRecActif(recordingsList[0]);
    QA.on(/^films?(\?|$)/, () => { n++; throw new Error('qa'); });
    await chargerEnregistrements();
    await QA.att(() => n >= 2, 2000);
    return (fichiers.length === 1 && /\.webm$/.test(fichiers[0]) && QA.toasts.some(x => x.erreur && x.texte.includes(fichiers[0])) && actif && n >= 2) || { fichiers, toasts: QA.toasts, actif, n };
  }));

  await cas('#28 an evicted file leaves no dead tab in the editor', async () => dans(async () => {
    QA.figer();
    const ecrit = i => ({ type: 'ecrit', chemin: `f${i}.txt`, outil: 'qa', existe: true, avant: 'a\n', apres: 'b\n', seq: i });
    hydraterScene([...Array(25).keys()].map(ecrit), { archive: true });
    for (let i = 24; i > 18; i--) fermerOngletEditeur(`f${i}.txt`);
    hydraterScene([25, 26, 27, 28, 29, 30, 31].map(ecrit), { archive: true });
    const vu = {};
    try { majOngletsEditeur(); vu.onglets = ordreOngletsEd.every(ch => fichiersTouches.has(ch)); } catch (e) { vu.onglets = false; }
    return vu.onglets || vu;
  }));

  await cas('#32 #52 a closed tab can come back, patterns are shown as text', async () => dans(async () => {
    QA.figer();
    const vu = {};
    hydraterScene([{ type: 'ecrit', chemin: 'f31.txt', outil: 'qa', existe: true, avant: 'a\n', apres: 'b\n' }]);
    ouvrirFichierParChemin('f31.txt');
    fermerOngletEditeur('f31.txt');
    ouvrirFichierParChemin('f31.txt');
    vu.rouvert = [...document.querySelectorAll('.ed-tab')].some(x => x.title.includes('f31.txt'));
    hydraterScene([{ type: 'lu', chemin: 'a.rs', outil: 'search_files', motif: 'Vec<String>', contenu: 'x' }]);
    vu.motif = QA.q('#fil-liste').textContent.includes('Vec<String>');
    return Object.values(vu).every(Boolean) || vu;
  }));

  await cas('#29 #54 long files: right line numbers after a second read, "load more" can be tried again', async () => dans(async () => {
    QA.figer();
    const lignes = (de, n) => Array.from({ length: n }, (_, i) => `L${de + i}`);
    ouvrirFichierParChemin('gros.txt');
    Object.assign(fichiersTouches.get('gros.txt'), { lignesHtml: lignes(2960, 300), winDebut: 2960, winFin: 3259, hasPrev: true, hasMore: true, totalLignes: 5000, debut: 3000, fin: 3010 });
    creerOuMajEntreeLu({ type: 'lu', chemin: 'gros.txt', outil: 'read_file', lignesHtml: lignes(1, 1200), debut: 3100, fin: 3110, totalLignes: 5000 });
    const e = fichiersTouches.get('gros.txt');
    const vu = { debut: e.winDebut === 1 && e.lignesHtml[0] === 'L1' };
    QA.on(/^scene-file/, () => { throw new Error('qa'); });
    Object.assign(e, { winDebut: 1, winFin: 1200, hasMore: true });
    fichierAffiche = e;
    QA.q('#ed-code').replaceChildren(creerBarreChunk(e, 'next'));
    QA.toasts.length = 0;
    const libelle = QA.q('#ed-code .ed-chunk-bar').textContent;
    QA.q('#ed-code .ed-chunk-bar').click();
    await QA.pause(200);
    vu.barre = QA.q('#ed-code .ed-chunk-bar')?.disabled === false && QA.q('#ed-code .ed-chunk-bar').textContent === libelle;
    vu.dit = QA.toasts.some(x => x.erreur);
    return Object.values(vu).every(Boolean) || { ...vu, winDebut: e.winDebut };
  }));

  await cas('#30 #31 leaving an archive gives the live view back whole', async () => dans(async () => {
    QA.figer();
    hydraterScene([{ type: 'lu', chemin: 'commun.txt', outil: 'qa', contenu: 'x' }]);
    const ev = n => ({ type: 'lu', chemin: `recu-${n}.txt`, outil: 'qa', contenu: 'x' });
    enJeu = true;
    attente.push(ev(1), ev(2), ev(3));
    QA.on(/^sessions-saved/, () => ({ ok: true, archive: { id: 'qa', title: 'qa', events: [1, 2, 3].map(i => ({ type: 'ecrit', chemin: `archive-${i}.txt`, outil: 'qa', existe: true, avant: 'a\n', apres: 'b\n' })) } }));
    await chargerSessionArchive('qa');
    const fileVide = attente.length === 0;
    archiveMode.liveBackup.bufferedEvents.push(...Array.from({ length: 60 }, (_, i) => ev(i + 4)));
    quitterModeArchive();
    enJeu = false;
    await QA.pause(100);
    const fil = QA.q('#fil-liste').textContent;
    const vu = { fileVide, tampon: ['recu-1.txt', 'recu-3.txt', 'recu-4.txt', 'recu-63.txt'].every(x => fil.includes(x)) };
    const ligne = [...document.querySelectorAll('#fil-liste .fil-item.cliquable')].find(x => x.textContent.includes('commun.txt'));
    fichierAffiche = null;
    ligne?.click();
    vu.clic = !!(await QA.att(() => fichierAffiche?.chemin === 'commun.txt', 1000));
    return Object.values(vu).every(Boolean) || vu;
  }));

  await cas('#53 back from an archive: every waiting event is there, the count of changed files is the live one', async () => dans(async () => {
    QA.figer();
    const ecrit = nom => ({ type: 'ecrit', chemin: nom, outil: 'qa', existe: true, avant: 'a\n', apres: 'b\n' });
    QA.on(/^sessions-saved/, () => ({ ok: true, archive: { id: 'qa', title: 'qa', events: [1, 2, 3].map(i => ecrit(`archive-${i}.txt`)) } }));
    resetVueStudio();
    hydraterScene([ecrit('direct.txt')]);
    const modifies = () => Number(QA.q('#stat-modifies').textContent);
    const direct0 = modifies();
    await chargerSessionArchive('qa');
    const vu = { direct0, archive: modifies() };
    quitterModeArchive();
    vu.direct = modifies();
    await chargerSessionArchive('qa');
    archiveMode.liveBackup.bufferedEvents.push(...Array.from({ length: 60 }, (_, i) => ecrit(`recu-${i}.txt`)));
    quitterModeArchive();
    vu.recus = historiqueScene.filter(e => /^recu-/.test(e.chemin || e.ev?.chemin || '')).length;
    return (vu.archive === 3 && direct0 !== 3 && vu.direct === direct0 && vu.recus === 60) || vu;
  }));

  await cas('#33 #72 #81 changing the language translates everything, without mixed or raw texts', async () => {
    const vu = await dans(async () => {
      const r = {};
      langue = 'en'; appliquerTextes();
      r.tailleEn = formaterTailleOctets(12288).endsWith('KB');
      langue = 'fr'; appliquerTextes();
      r.tailleFr = formaterTailleOctets(12288).endsWith('Ko');
      ouvrirOnglet('integrer');
      const etapes = () => QA.q('#integrer-blocs').textContent;
      await QA.att(() => etapes().length > 50, 4000);
      await QA.pause(200);
      const fr = etapes();
      langue = 'en'; appliquerTextes();
      r.integrer = !!(await QA.att(() => etapes().length > 50 && etapes() !== fr, 1500));
      langue = 'fr';
      const brut = QA.q('#film-telecharger-brut');
      brut.hidden = false;
      appliquerTextes();
      r.gabarits = [...document.querySelectorAll('[data-t]')].filter(e => /\{\w+\}/.test(e.textContent)).map(e => e.id || e.dataset.t);
      r.gabarits = r.gabarits.length === 0 || r.gabarits;
      const s = [{ id: 's1', client: 'qa', calls: 3, active: 1 }, { id: 's2', client: 'qa', calls: 2, active: 0 }];
      majConfortBadges({ enMarche: true, sessions: s });
      r.anglais = !/0 prompt|1 prompt|call\(s\)/.test(document.body.textContent);
      return r;
    });
    await page('&embed=1&widget=projects', 0);
    vu.widget = await dans(async () => {
      const lang = langue === 'fr' ? 'en' : 'fr';
      window.postMessage({ type: 'rebound:set-lang', lang }, '*');
      return !!(await QA.att(() => QA.q('[data-t="ui.tab.projects"]').textContent === TEXTES[lang]['ui.tab.projects'], 1500));
    });
    return Object.values(vu).every(x => x === true) || vu;
  });
  await cas('#35 #37 #51 menus stay under their button, Escape closes them, the focus comes back', async () => dans(async () => {
    QA.figer();
    const mcp = dernierMcp, sess = n => ['s1', 's2'].map(id => ({ id, client: 'qa', label: id, calls: n, active: 0, idleSec: 5, lastTool: 'grep' }));
    afficherMcp({ ...mcp, sessions: sess(1) });
    const zone = QA.q('#sessions-pilules');
    await QA.att(() => !zone.hidden && zone.querySelector('.sessions-menu-pop'));
    zone.querySelector('button').click();
    await QA.pose(zone.querySelector('.sessions-menu-pop'));
    const ecart = () => { const p = zone.querySelector('.sessions-menu-pop'), b = zone.querySelector('button').getBoundingClientRect(), r = p.getBoundingClientRect(); return p.hidden ? 'ferme' : Math.abs(r.top - (b.bottom + 6)); };
    const vu = { ouvert: ecart() };
    afficherMcp({ ...mcp, sessions: sess(2) });
    await QA.pause(300);
    await QA.pose(zone.querySelector('.sessions-menu-pop'));
    vu.redessine = ecart();
    fermerTousMenus();
    majPlanStudio({ hasPlan: true, title: 'qa', totalSteps: 1, doneSteps: 0, steps: [{ id: '1', title: 'pas', status: 'in_progress' }] });
    const pop = QA.q('#live-plan-pop'), pilule = QA.q('#live-plan-pill');
    pilule.click();
    await QA.pause(300);
    await QA.pose(pop);
    const r = pop.getBoundingClientRect();
    vu.plan = pop.hidden ? 'ferme' : Math.abs(r.top - (pilule.getBoundingClientRect().bottom + 6));
    fermerTousMenus();
    const b = QA.q('#btn-palette');
    b.focus();
    confirmerAction('qa', () => {}, { always: true });
    QA.q('#btn-confirm-cancel').click();
    vu.focus = document.activeElement === b;
    await QA.multi();
    const plus = QA.q('.multi-tile .ui-more-btn');
    plus.click();
    const ouvert = plus.closest('.ui-more-wrap').classList.contains('ouvert');
    QA.touche(plus, 'Escape');
    vu.echap = ouvert && !plus.closest('.ui-more-wrap').classList.contains('ouvert');
    return (vu.ouvert < 3 && vu.redessine < 3 && vu.plan < 3 && vu.focus && vu.echap) || vu;
  }));

  await cas('#46 #47 #48 #79 after a project change nothing of the old one stays, late previews are dropped', async () => dans(async () => {
    QA.figer();
    const vu = {};
    const cadre = QA.q('#apercu-frame');
    cadre.dataset.liveUrl = 'http://127.0.0.1:1/'; QA.q('#ed-copier').disabled = false;
    QA.q('#stat-cmds').textContent = '4'; QA.q('#stat-modifies').textContent = '3';
    resetVueStudio();
    vu.cadre = !cadre.dataset.liveUrl;
    vu.boutons = ['#ed-copier', '#ed-copier-chemin', '#ed-ouvrir-os', '#ed-prev-hunk', '#ed-next-hunk'].every(s => QA.q(s).disabled);
    vu.compteurs = QA.q('#stat-cmds').textContent === '0' && QA.q('#stat-modifies').textContent === '0';
    let lache;
    QA.on(/^scene-file/, () => new Promise(r => { lache = () => r({ ok: true, texte: 'contenu tardif de a' }); }), (_, c) => c.includes('a.md'));
    ongletInspecteur = 'apercu'; majDispositionStudio(); apercuMode = 'file';
    const doc = (chemin, apres) => ({ chemin, existe: true, avant: null, apres, etat: 'r', outil: 'qa' });
    fichierAffiche = doc('a.md', null);
    rendreApercuAdaptatif(false);
    await QA.att(() => lache);
    fichierAffiche = doc('b.md', 'contenu de b');
    await rendreApercuAdaptatif(false);
    lache();
    await QA.pause(150);
    const texte = QA.q('#apercu-rich').textContent;
    vu.apercu = texte.includes('contenu de b') && !texte.includes('tardif');
    return Object.values(vu).every(Boolean) || { ...vu, texte };
  }));

  await cas('#55 #58 #62 Multi tiles: folders stay as left, a clicked tab shows, live outline', async () => dans(async a => {
    await QA.multi();
    QA.figer();
    if (multiSseSource) { multiSseSource.close(); multiSseSource = null; }
    const st = multiStates.get(a), refs = multiTileEls.get(a), vu = {};
    await QA.pause(300);
    const entree = (chemin, plus) => ({ chemin, existe: true, avant: null, apres: null, ops: null, etat: 'r', outil: 'qa', raison: '', erreur: '', ...plus });
    st.tree = ['src/a/x.js', 'src/a/y.js', 'src/z.js']; st.treeLoaded = true;
    const dossier = nom => [...refs.root.querySelectorAll('details')].find(d => d.querySelector('summary').textContent.includes(nom));
    rendreArbreTuileMulti(refs, st);
    const avant = [dossier('a').open, dossier('src').open];
    dossier('a').querySelector('summary').click(); dossier('src').querySelector('summary').click();
    await QA.pause(50);
    rendreArbreTuileMulti(refs, st);
    vu.dossiers = dossier('a').open === !avant[0] && dossier('src').open === !avant[1];
    for (const f of ['un.js', 'deux.js']) { st.files.set(f, entree(f, { apres: `contenu ${f}`, lignesHtml: [`contenu ${f}`] })); if (!st.tabOrder.includes(f)) st.tabOrder.push(f); }
    st.selectedFile = 'un.js';
    majTuileMulti(st, true);
    multiLiveFollow = false; st.dirtyCode = false;
    [...refs.root.querySelectorAll('.multi-tab')].find(x => x.textContent.includes('deux.js')).click();
    await QA.pause(100);
    vu.onglet = refs.root.textContent.includes('contenu deux.js');
    st.mcp = { ...(st.mcp || dernierMcp), enCours: [{ outil: 'execute_command', cible: 'qa', depuisMs: 10 }] };
    majTuileMulti(st, true);
    vu.direct = refs.root.dataset.liveMode === 'cmd' && /inset/.test(getComputedStyle(refs.root).boxShadow);
    return Object.values(vu).every(Boolean) || { ...vu, avant, mode: refs.root.dataset.liveMode };
  }, mcpA.port));

  await cas('#56 #67 terminal: a cancelled replay keeps the whole output, a second command waits for the first', async () => {
    const rejeu = await dans(async () => {
      QA.figer();
      tlReplayActif = true;
      const sortie = Array.from({ length: 12 }, (_, i) => `ligne ${i + 1}`).join('\n');
      const p = rejouerCmdAnimee({ commande: 'qa-rejeu', ok: true, sortie }, tlReplayGen);
      const lignes = () => [...document.querySelectorAll('#terminal .term-bloc')].find(x => x.textContent.includes('qa-rejeu'))?.querySelectorAll('.term-sortie > div').length || 0;
      await QA.att(() => lignes() >= 2, 5000);
      const vues = lignes();
      tlReplayActif = false;
      await p;
      return { vues, apres: lignes() };
    });
    await page();
    const envois = await dans(async () => {
      await QA.ide('commun.txt');
      const r = QA.retenir(/^studio-exec$/);
      QA.on(/^studio-exec$/, async () => { await QA.pause(300); return { ok: true, done: true, exitCode: 0, output: 'fini' }; });
      for (const c of ['echo un', 'echo deux']) { QA.q('#ide-term-input').value = c; QA.q('#ide-term-run').click(); }
      await QA.pause(150);
      const n = QA.envois(/^studio-exec$/).length, reste = QA.q('#ide-term-input').value;
      await r.lacher();
      return { n, reste };
    });
    return (rejeu.vues < 12 && rejeu.apres === 12 && envois.n === 1 && envois.reste === 'echo deux') || { rejeu, envois };
  });

  await cas('#59 #60 session cards at the keyboard: Enter on the pencil does not filter, a redraw keeps the focus', async () => dans(async () => {
    QA.figer();
    const liste = s => ['s1', 's2'].map(id => ({ id, client: 'qa', label: id, calls: 2, active: 0, idleSec: s, lastTool: 'grep' }));
    majBandeauSessionsStudio(liste(10));
    const carte = () => QA.q('#studio-sessions-strip [data-sid="s2"]');
    const crayon = carte().querySelector('.sess-card-rename');
    const e = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true });
    crayon.dispatchEvent(e);
    const vu = { crayon: !e.defaultPrevented && sessionFiltre === '' };
    majBandeauSessionsStudio(liste(10));
    carte().focus();
    const avant = document.activeElement === carte();
    majBandeauSessionsStudio(liste(30));
    majBandeauSessionsStudio(liste(30).map(s => ({ ...s, calls: 3 })));
    vu.focus = avant && document.activeElement === carte();
    return Object.values(vu).every(Boolean) || vu;
  }));

  await cas('#61 #63 #65 #66 small ones: a new pin stays, a folded card stays folded, accents, stale tooltip', async () => {
    ecrire(projA, 'r\u00e9sum\u00e9.md', 'accents\n');
    await page();
    return dans(async () => {
      const vu = {};
      QA.on(/^favoris$/, () => ({ ok: true }));
      favorisDossiers = Array.from({ length: 8 }, (_, i) => `D:/fav${i}`);
      basculerFavori('D:/neuf');
      await QA.pause(50);
      vu.favori = QA.envois(/^favoris$/)[0]?.corps.favoris?.[0] === 'D:/neuf';
      ouvrirOnglet('reglages');
      const maj = { updateAvailable: true, latestVersion: '99.9.9', currentVersion: '1.0.0', releases: [], notes: '' };
      dernierUpdate = maj;
      majAffichageUpdate(maj);
      const carte = QA.q('#carte-mises-a-jour');
      await QA.pause(80);
      const ouverte = carte.open;
      carte.querySelector('summary').click();
      await QA.pause(200);
      majAffichageUpdate(maj);
      vu.carte = ouverte && !carte.open;
      QA.q('#btn-palette').click();
      if (!trouver('r\u00e9sum\u00e9.md')) ajouterFichier('r\u00e9sum\u00e9.md', false);
      QA.taper('#palette-input', '@resume');
      vu.accents = !!(await QA.att(() => QA.q('#palette-list').textContent.includes('r\u00e9sum\u00e9.md'), 1000));
      QA.q('#palette-fermer').click();
      const el = QA.q('#mcp-resume');
      const survol = () => { for (const t of ['pointerover', 'mouseover', 'pointerenter', 'mouseenter']) el.dispatchEvent(new PointerEvent(t, { bubbles: true, pointerType: 'mouse' })); };
      QA.figer();
      el.title = 'vieille erreur'; survol();
      const pose = el.dataset.tooltip === 'vieille erreur';
      el.title = ''; survol();
      vu.infobulle = pose && !el.dataset.tooltip;
      return Object.values(vu).every(Boolean) || { ...vu, pose };
    });
  });

  await cas('#82 a preference the server could not keep is said', async () => dans(async () => {
    const vu = {}, avant = langue;
    QA.on(/^(prefs|favoris|theme|langue)$/, () => ({ ok: false, message: 'qa-disque-plein' }));
    const dit = async geste => { QA.toasts.length = 0; geste(); return !!(await QA.att(() => QA.toasts.some(x => x.erreur && x.texte.includes('qa-disque-plein')), 1500)); };
    vu.prefs = await dit(() => sauverPrefs({ density: 'compact' }));
    vu.favori = await dit(() => basculerFavori('D:/qa-pref'));
    ouvrirOnglet('reglages');
    vu.theme = await dit(() => QA.q('#theme').dispatchEvent(new Event('change')));
    vu.langue = await dit(() => document.querySelector(`[data-lang-choice]:not([data-lang-choice="${avant}"])`).click());
    langue = avant; localStorage.setItem('langue', avant); appliquerTextes();
    return Object.values(vu).every(Boolean) || vu;
  }));

  await cas('#36 #38 #39 #73 #77 small windows and full screen: nothing cut, nothing hidden behind', async () => {
    const taille = (width, height) => cdp.send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: false });
    const vu = {};
    try {
      await taille(400, 600);
      await page('&embed=1&widget=editor', 0);
      vu.widget = await dans(async () => { await QA.att(() => document.body.className.includes('geo-')); return getComputedStyle(QA.q('.studio-topbar')).display === 'none'; });
      await taille(300, 700);
      await page();
      vu.etroit = await dans(async () => {
        QA.q('#modal-changelog').hidden = false;
        const croix = QA.q('#changelog-fermer').getBoundingClientRect().right <= innerWidth;
        QA.q('#modal-changelog').hidden = true;
        const boite = document.createElement('div');
        boite.style.cssText = 'width:205px;position:absolute;left:0;top:0';
        boite.innerHTML = '<div class="ais-browsers-body"><div class="ais-browser-row"><span>Google Chrome</span><div class="ais-browser-acts"><label class="ais-auto-pill"><input type="checkbox">Auto</label><button class="mini-btn">Disconnect</button></div></div></div>';
        document.body.append(boite);
        const bord = boite.querySelector('button').getBoundingClientRect().right;
        boite.remove();
        return (croix && bord <= 205) || { croix, bord };
      });
      await taille(1280, 860);
      await page();
      vu.plein = await dans(async () => {
        QA.touche(document.body, 'F11');
        await QA.att(() => document.body.classList.contains('plein'), 1000);
        await QA.pause(350);
        const r = QA.q('#zone-studio').getBoundingClientRect();
        const ok = document.body.classList.contains('plein') && r.top <= 1 && r.height >= innerHeight - 2;
        document.body.classList.remove('plein');
        QA.q('#modal-doctor').hidden = false;
        toast('qa');
        await QA.pause(350);
        const b = QA.q('#toast').getBoundingClientRect();
        const dessus = QA.q('#toast').contains(document.elementFromPoint(b.left + b.width / 2, b.top + b.height / 2));
        QA.q('#modal-doctor').hidden = true;
        return (ok && dessus) || { ok, dessus, haut: r.top };
      });
    } finally { await cdp.send('Emulation.clearDeviceMetricsOverride'); }
    return Object.values(vu).every(x => x === true) || vu;
  });

  await cas('#12 #13 #74 #75 #78 state texts and badges are readable in every theme', async () => dans(async () => {
    QA.figer();
    const c = (cls, tag = 'span') => `<${tag} class="${cls}">texte</${tag}>`;
    const cas3 = {
      ...Object.fromEntries(['reglages-scope-badge', 'badge-surcharge', 'groupe-ov-pill', 'tab-badge-proj', 'live-statut inactif-alerte', 'puce-etoile epingle', 'sess-card-idle warn', 'multi-tile-status idle-warn',
        'map-crossing-pill', 'tree-zone-host', 'tree-zone-shared', 'sess-zone-tag', 'fr-err', 'fr-step fait', 'fr-keyword-wrap', 'ed-mode-badge badge-lu', 'apercu-statut loading', 'ais-launch-badge', 'term-chrono',
        'term-running-pill', 'term-badge run', 'agent-bulle-verdict diff', 'agent-bulle-verdict ko', 'ed-tab-dirty', 'badge-fav-pin', 'cl-pill current', 'proj-rules-badge'].map(x => [x, c(x)])),
      'fr-warn-box strong': `<div class="fr-warn-box">${c('', 'strong')}</div>`,
      'touche-r': `<div class="arbre"><div class="f touche-r">${c('f-badge')}</div></div>`,
      'ouvre-live': '<div class="arbre"><details class="ouvre-live"><summary>texte</summary></details></div>',
      ...Object.fromEntries(['sess-tag:--sess-c', 'agent-bulle-sess:--agent-c', 'f-agent:--agent-c', 'ed-tab-sess:--sess-c'].flatMap(x => { const [cls, v] = x.split(':'); return SESSION_COULEURS.map(k => [`${cls} ${k}`, `<span class="${cls}" style="${v}:${k}">texte</span>`]); })),
    };
    const cas45 = { 'radar strong': '<div class="apercu-radar"><strong>texte</strong></div>', 'radar doux': '<div class="apercu-radar"><span class="doux">texte</span></div>', 'radar puce': `<div class="apercu-radar">${c('apercu-radar-chip', 'button')}</div>` };
    const boite = Object.assign(document.createElement('div'), { className: 'carte' });
    boite.style.cssText = 'position:absolute;top:0;left:0;width:600px;animation:none';
    document.body.append(boite);
    const style = document.createElement('style');
    style.textContent = '*,*::before,*::after{animation:none!important;transition:none!important}';
    document.head.append(style);
    const depart = document.documentElement.dataset.theme, faibles = [];
    const themes = themesConnus.map(th => th.id);
    if (themes.length < 30) return { themes };
    for (const theme of themes) {
      appliquerTheme(theme);
      for (const [lot, seuil] of [[cas3, 3], [cas45, 4.5]]) for (const [nom, html] of Object.entries(lot)) {
        boite.innerHTML = html;
        const el = boite.querySelector('strong, summary, .f-badge, .doux, button') || boite.firstElementChild;
        const v = QA.contraste(el);
        if (v < seuil) faibles.push(`${theme} ${nom} ${v.toFixed(2)}`);
      }
      boite.innerHTML = '<div class="aistudio-ctx-track"><span class="aistudio-ctx-fill warn"></span></div><div class="multi-tile-code"><div class="l find-match">x</div></div>';
      for (const s of ['.aistudio-ctx-fill', '.find-match']) if (getComputedStyle(boite.querySelector(s)).backgroundColor === 'rgba(0, 0, 0, 0)') faibles.push(`${theme} ${s} sans fond`);
    }
    boite.remove(); style.remove();
    appliquerTheme(depart);
    if (document.querySelectorAll('#theme input').length !== themes.length) faibles.push('gallery: a theme is missing');
    return faibles.length === 0 || faibles;
  }));

  await cas('the widget page offers every theme of the gallery', async () => dans(async () => {
    ouvrirOnglet('integrer');
    await QA.att(() => document.querySelectorAll('#integrer-blocs .integrer-cat-btn').length > 1, 6000);
    const liste = () => [...document.querySelectorAll('#integrer-blocs select')].find(s => [...s.options].some(o => o.value === 'retro-desktop'));
    for (const b of document.querySelectorAll('#integrer-blocs .integrer-cat-btn')) { b.click(); if (await QA.att(liste, 1500)) break; }
    const n = liste()?.options.length;
    return n === themesConnus.length + 1 || { n, themes: themesConnus.length };
  }));

  // Last on purpose: on a broken build this one freezes the page.
  await cas('#40 a Multi tile does not retry a failed read in a loop', async () => dans(async a => {
    await QA.multi();
    QA.figer();
    if (multiSseSource) { multiSseSource.close(); multiSseSource = null; }
    const st = multiStates.get(a), refs = multiTileEls.get(a);
    await QA.pause(300);
    let n = 0;
    QA.on(/^scene-file/, async () => { if (++n > 20) await new Promise(() => {}); throw new Error('qa'); });
    st.files.set('gros.txt', { chemin: 'gros.txt', existe: true, avant: null, apres: null, ops: null, etat: 'r', outil: 'qa', raison: '', erreur: '', lignesHtml: Array(100).fill('x'), winDebut: 1, winFin: 100, debut: 900, fin: 905, totalLignes: 2000 });
    st.selectedFile = 'gros.txt';
    rendreCodeTuileMulti(refs, st);
    await QA.pause(500);
    return n === 1 || { n };
  }, mcpA.port));
//SUITE
//SUITE
}

(async () => {
  const results = [];
  const ok = (name, cond, info = '') => {
    results.push((cond ? 'OK   ' : 'FAIL ') + ' ' + name + (cond ? '' : '  -> ' + String(info).slice(0, 600)));
  };

  if (!fs.existsSync(SRC_BIN)) {
    console.error(`FAIL  Binary not built: ${SRC_BIN}`);
    process.exit(1);
  }
  const browserBin = findBrowser();
  if (!browserBin) {
    if (process.env.CI) {
      console.log('OK    test-ui-browser skipped (no Chromium/Edge binary in CI environment)');
      process.exit(0);
    }
    console.error('FAIL  No Chromium/Edge browser found for test-ui-browser.js');
    process.exit(1);
  }

  const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'rebound-ui-qa-'));
  const binDir = path.join(tmpRoot, 'bin');
  const homeDir = path.join(tmpRoot, 'home');
  const projA = path.join(tmpRoot, 'proj-alpha');
  const projB = path.join(tmpRoot, 'proj-beta');
  const projC = path.join(tmpRoot, 'proj-gamma');
  const profileDir = path.join(tmpRoot, 'browser-profile');
  fs.mkdirSync(binDir, { recursive: true });
  fs.mkdirSync(homeDir, { recursive: true });
  fs.mkdirSync(projA, { recursive: true });
  fs.mkdirSync(projB, { recursive: true });
  fs.mkdirSync(projC, { recursive: true });
  fs.mkdirSync(profileDir, { recursive: true });

  // Copy release binary into an isolated folder with NO interface/ directory on disk,
  // so every asset (index.html, app.js, /modules/integrate.js, CSS, textes.json) is served from include_bytes!
  const isolatedBin = path.join(binDir, path.basename(SRC_BIN));
  fs.copyFileSync(SRC_BIN, isolatedBin);
  if (process.platform !== 'win32') fs.chmodSync(isolatedBin, 0o755);
  // Dev loop only: REBOUND_QA_INTERFACE=<dir> serves another interface/ folder without a rebuild
  // (an older one must turn the new checks red, the edited one must turn them green).
  if (process.env.REBOUND_QA_INTERFACE) fs.cpSync(process.env.REBOUND_QA_INTERFACE, path.join(binDir, 'interface'), { recursive: true });

  fs.writeFileSync(path.join(projA, 'index.html'), '<!doctype html><h1>Alpha</h1>\n');
  fs.writeFileSync(path.join(projA, 'main.js'), 'const speed = 16;\nconsole.log(speed);\n');
  fs.writeFileSync(path.join(projB, 'app.py'), 'def hello():\n    return "beta"\n');

  const procs = [];
  let cdp = null;
  const pageExceptions = [];
  const consoleErrors = [];
  const failedHttp = [];

  try {
    const mcpA = await startMcpServer(isolatedBin, tmpRoot, projA, homeDir, 'qa-token-alpha-0001');
    procs.push(mcpA.child);
    const mcpB = await startMcpServer(isolatedBin, tmpRoot, projB, homeDir, 'qa-token-beta-0002');
    procs.push(mcpB.child);
    const ui = await startUiServer(isolatedBin, tmpRoot, homeDir);
    procs.push(ui.child);

    const browser = await launchHeadlessBrowser(browserBin, profileDir);
    procs.push(browser.child);
    cdp = browser.cdp;

    await cdp.send('Runtime.enable');
    await cdp.send('Page.enable');
    await cdp.send('Network.enable');
    if (process.env.REBOUND_QA_SLOW) await cdp.send('Page.addScriptToEvaluateOnNewDocument', { source: ANSWERS_SLOWED(process.env.REBOUND_QA_SLOW) });
    // Force prefers-reduced-motion: no-preference so headless Windows Server / macOS CI runners
    // (which inherit OS reduced-motion defaults) still exercise live Studio typing animations.
    await cdp.send('Emulation.setEmulatedMedia', {
      features: [{ name: 'prefers-reduced-motion', value: 'no-preference' }],
    });

    cdp.on('Runtime.exceptionThrown', params => {
      const d = params.exceptionDetails || {};
      const desc = d.exception?.description || d.text || JSON.stringify(d);
      const loc = d.url ? `${d.url}:${(d.lineNumber || 0) + 1}` : '';
      pageExceptions.push(`${desc} ${loc}`.trim());
    });
    cdp.on('Runtime.consoleAPICalled', params => {
      if (params.type === 'error') {
        const msg = (params.args || []).map(a => a.value ?? a.description ?? '').join(' ');
        consoleErrors.push(msg);
      }
    });
    cdp.on('Network.responseReceived', params => {
      const r = params.response || {};
      if (r.status >= 400 && String(r.url || '').startsWith(`http://127.0.0.1:${ui.port}`)) {
        failedHttp.push(`${r.status} ${r.url.replace(/[?&]t=[0-9a-f]+/gi, '')}`);
      }
    });

    let nbServeurs = 0;
    const nouveauServeur = async () => {
      const dossier = path.join(tmpRoot, `proj-extra-${++nbServeurs}`);
      fs.mkdirSync(dossier, { recursive: true });
      const s = await startMcpServer(isolatedBin, tmpRoot, dossier, homeDir, `qa-token-extra-${nbServeurs}`);
      procs.push(s.child);
      return { ...s, dossier };
    };
    const verifierDefauts = () => controlesDefauts({ cdp, ok, ui, mcpA, mcpB, projA, projB, nouveauServeur });
    // Dev loop only: REBOUND_QA_ONLY=<regex> runs the matching checks of section 8 alone.
    if (process.env.REBOUND_QA_ONLY) { await verifierDefauts(); return; }

    // 1. Direct boot on standalone embedded binary (default tab)
    await cdp.send('Page.navigate', { url: ui.url });
    const bootState = await waitFor(async () => {
      const st = await cdp.evalJson(`({
        ready: document.readyState,
        connErr: document.querySelector('#connexion')?.hidden === false ? document.querySelector('#connexion')?.textContent : '',
        hasInstances: typeof instancesConnues !== 'undefined' ? instancesConnues.length : -1,
        hasTextes: typeof TEXTES !== 'undefined' && Boolean(TEXTES && TEXTES.en && Object.keys(TEXTES.en).length > 50)
      })`);
      if (pageExceptions.length > 0) return st;
      return st.ready === 'complete' && st.hasTextes && st.hasInstances >= 2 ? st : null;
    }, 12000, 150);
    ok(
      '1. Standalone embedded binary boots cleanly with 2 instances, i18n, and zero exceptions',
      pageExceptions.length === 0 && !bootState.connErr && bootState.hasTextes && bootState.hasInstances >= 2,
      JSON.stringify({ bootState, pageExceptions })
    );

    // Dismiss onboarding guide if shown
    await cdp.evalJson(`(() => { if (typeof fermerGuide === 'function') fermerGuide(true); else { const b = document.querySelector('#guide-skip'); if (b && !document.querySelector('#modal-guide')?.hidden) b.click(); } return true; })()`);
    await sleep(120);

    // 2. Direct boot with deep-link query params (every tab + embed) to catch any TDZ/startup bug
    for (const suffix of ['&tab=integrer', '&tab=credits', '&tab=studio', '&tab=seance', '&tab=reglages', '&embed=1&widget=studio']) {
      const beforeEx = pageExceptions.length;
      await cdp.send('Page.navigate', { url: ui.url + suffix });
      const deepSt = await waitFor(async () => {
        const st = await cdp.evalJson(`({
          ready: document.readyState,
          hasTextes: typeof TEXTES !== 'undefined' && Boolean(TEXTES && TEXTES.en && Object.keys(TEXTES.en).length > 50),
          hasInstances: typeof instancesConnues !== 'undefined' ? instancesConnues.length : -1,
          intBtns: document.querySelectorAll('#integrer-blocs .integrer-cat-btn').length,
          intRawKey: /ui\\.integrate\\./.test(document.querySelector('#integrer-blocs')?.textContent || '')
        })`);
        if (pageExceptions.length > beforeEx) return st;
        if (suffix === '&tab=integrer' && st.intBtns < 4) return null;
        return st.ready === 'complete' && st.hasTextes && st.hasInstances >= 2 ? st : null;
      }, 10000, 150);
      const intOk = suffix !== '&tab=integrer' || (deepSt.intBtns >= 4 && !deepSt.intRawKey);
      ok(
        `2. Deep-link boot (${suffix}) initializes cleanly without TDZ or runtime errors`,
        pageExceptions.length === beforeEx && deepSt.hasTextes && deepSt.hasInstances >= 2 && intOk,
        JSON.stringify({ suffix, deepSt, newExceptions: pageExceptions.slice(beforeEx) })
      );
    }

    // Return to normal dashboard URL
    await cdp.send('Page.navigate', { url: ui.url });
    await waitFor(async () => cdp.evalJson(`typeof instancesConnues !== 'undefined' && instancesConnues.length >= 2 && typeof TEXTES !== 'undefined' && Object.keys(TEXTES.en || {}).length > 50`), 10000, 150);
    await cdp.evalJson(`(() => { if (typeof fermerGuide === 'function') fermerGuide(true); else { const b = document.querySelector('#guide-skip'); if (b && !document.querySelector('#modal-guide')?.hidden) b.click(); } return true; })()`);
    await sleep(100);

    // 3. Studio Solo + live MCP edit_file verifying Rust pre-computed intra-line diff (hm -> diff-seg-add)
    await cdp.evalJson(`(() => { document.querySelector('[data-onglet="studio"]')?.click(); return true; })()`);
    await waitFor(async () => cdp.evalJson(`document.querySelector('[data-panneau="studio"]')?.hidden === false`), 8000, 120);
    await cdp.evalJson(`(() => { if (typeof instancePort !== 'undefined') { instancePort = ${mcpA.port}; if (typeof resetVueStudio === 'function') resetVueStudio(); if (typeof sonderScene === 'function') sonderScene(); } return true; })()`);
    await callMcpTool(mcpA.port, mcpA.token, 'edit_file', {
      path: 'main.js',
      old_text: 'const speed = 16;',
      new_text: 'const speed = 24;',
    });
    const soloLive = await waitFor(async () => {
      const st = await cdp.evalJson(`({
        edHtml: document.querySelector('#ed-code')?.innerHTML || '',
        edStats: document.querySelector('#ed-stats')?.textContent || '',
        multiCount: document.querySelector('#studio-multi-count')?.textContent?.trim() || ''
      })`);
      return st.edHtml.includes('diff-seg-add') && st.edHtml.includes('24') ? st : null;
    }, 10000, 180);
    ok(
      '3. Studio Solo renders live MCP edit_file with Rust-precomputed intra-line diff (diff-seg-add) and stats',
      soloLive.edHtml.includes('diff-seg-add') && soloLive.edStats.includes('+1') && soloLive.multiCount === '2',
      JSON.stringify({ stats: soloLive.edStats, multiCount: soloLive.multiCount, snippet: soloLive.edHtml.slice(0, 260) })
    );

    // 3b. Studio Solo live animations: progressive typing (en-frappe, ligne-active, caret, efface, ligne-ecrite) & agent cursor
    await cdp.evalJson(`(() => {
      const zone = document.querySelector('#zone-studio');
      const code = document.querySelector('#ed-code');
      const cursors = document.querySelector('#agent-curseurs');
      const rec = {
        anime: typeof ANIME !== 'undefined' ? Boolean(ANIME) : null,
        vitesse: typeof vitesseStudio !== 'undefined' ? vitesseStudio : null,
        sawEnFrappe: false,
        sawEfface: false,
        sawLigneActive: false,
        sawLigneEcrite: false,
        sawCaret: false,
        sawCursorPret: false,
        sawCursorTape: false,
        typingFrames: 0,
        lastActiveLen: -1,
      };
      const sample = () => {
        if (code) {
          if (code.classList.contains('en-frappe')) rec.sawEnFrappe = true;
          if (code.querySelector('.l.efface')) rec.sawEfface = true;
          const act = code.querySelector('.l.ligne-active');
          if (act) {
            rec.sawLigneActive = true;
            const len = (act.textContent || '').length;
            if (len !== rec.lastActiveLen) {
              rec.lastActiveLen = len;
              rec.typingFrames++;
            }
          }
          if (code.querySelector('.l.ligne-ecrite')) rec.sawLigneEcrite = true;
          if (code.querySelector('.curseur')) rec.sawCaret = true;
        }
        if (cursors) {
          if (cursors.querySelector('.agent-curseur.pret')) rec.sawCursorPret = true;
          if (cursors.querySelector('.agent-curseur.tape')) rec.sawCursorTape = true;
        }
      };
      const obs = new MutationObserver(sample);
      if (zone) obs.observe(zone, { subtree: true, childList: true, attributes: true, characterData: true });
      window.__soloAnimObs = obs;
      window.__soloAnimRec = rec;
      return true;
    })()`);
    await callMcpTool(mcpA.port, mcpA.token, 'edit_file', {
      path: 'main.js',
      old_text: 'const speed = 24;',
      new_text: 'const speed = 42;\nconst boost = true;',
    });
    const soloAnimDone = await waitFor(async () => {
      const st = await cdp.evalJson(`({
        edHtml: document.querySelector('#ed-code')?.innerHTML || '',
        inFrappe: document.querySelector('#ed-code')?.classList.contains('en-frappe') || false,
        leftoverAEcrire: document.querySelectorAll('#ed-code .l.a-ecrire').length,
        rec: window.__soloAnimRec || null
      })`);
      return !st.inFrappe && st.edHtml.includes('42') && st.edHtml.includes('boost') && st.edHtml.includes('diff-seg-add') ? st : null;
    }, 10000, 120);
    await cdp.evalJson(`(() => { window.__soloAnimObs?.disconnect(); delete window.__soloAnimObs; return true; })()`);
    const sRec = soloAnimDone.rec || {};
    ok(
      '3b. Studio Solo plays full live edit animation (efface, en-frappe, progressive typing, caret, ligne-ecrite, agent cursor)',
      sRec.anime === true &&
        sRec.sawEnFrappe &&
        sRec.sawEfface &&
        sRec.sawLigneActive &&
        sRec.sawLigneEcrite &&
        sRec.sawCaret &&
        sRec.sawCursorPret &&
        sRec.sawCursorTape &&
        sRec.typingFrames >= 2 &&
        soloAnimDone.leftoverAEcrire === 0,
      JSON.stringify({ sRec, leftoverAEcrire: soloAnimDone.leftoverAEcrire })
    );

    // 4. Studio Multi + aggregated SSE (/api/events?scope=multi) + live edit visible on tile
    await cdp.evalJson(`(() => { document.querySelector('#studio-vue-multi')?.click(); return true; })()`);
    const studioMulti = await waitFor(async () => {
      const st = await cdp.evalJson(`({
        multiActive: document.querySelector('#zone-studio')?.classList.contains('vue-multi') || false,
        tiles: document.querySelectorAll('#studio-multi-grid .multi-tile').length,
        sseActive: typeof multiSseActif !== 'undefined' ? Boolean(multiSseActif) : false,
        soloPlanHidden: getComputedStyle(document.querySelector('#live-plan-wrap')).display === 'none',
        gridText: document.querySelector('#studio-multi-grid')?.textContent || ''
      })`);
      return st.multiActive && st.tiles === 2 && st.sseActive && st.gridText.includes('main.js') ? st : null;
    }, 10000, 150);
    await sleep(450);
    const multiInitCheck = await cdp.evalJson(`(() => {
      const stA = multiStates.get(${mcpA.port});
      return {
        feedLen: stA ? stA.feed.length : -1,
        animating: stA ? Boolean(stA.animating) : null,
        queueLen: stA ? stA.animQueue.length : -1,
      };
    })()`);
    ok(
      '4. Studio Multi streams 2 project tiles over aggregated SSE, shows main.js edit, hides solo plan pill, and avoids duplicate initial ingestion',
      studioMulti.multiActive &&
        studioMulti.tiles === 2 &&
        studioMulti.sseActive &&
        studioMulti.soloPlanHidden &&
        multiInitCheck.feedLen === 2,
      JSON.stringify({ tiles: studioMulti.tiles, sseActive: studioMulti.sseActive, soloPlanHidden: studioMulti.soloPlanHidden, multiInitCheck })
    );

    // 4a. Studio Multi live edit animation + no mid-animation tree/tab clobber + Active-filter wake-up animation
    await cdp.evalJson(`(() => {
      const grid = document.querySelector('#studio-multi-grid');
      const rec = {
        sawEnFrappe: false,
        sawEfface: false,
        sawLigneActive: false,
        sawLigneEcrite: false,
        sawCaret: false,
        sawCursorPret: false,
        sawCursorTape: false,
        typingFrames: 0,
        lastActiveLen: -1,
      };
      const sample = () => {
        const tile = grid?.querySelector('.multi-tile[data-port="${mcpA.port}"]');
        if (!tile) return;
        const code = tile.querySelector('.multi-tile-code');
        const cur = tile.querySelector('.agent-curseur');
        if (code) {
          if (code.classList.contains('en-frappe')) rec.sawEnFrappe = true;
          if (code.querySelector('.l.efface')) rec.sawEfface = true;
          const act = code.querySelector('.l.ligne-active');
          if (act) {
            rec.sawLigneActive = true;
            const len = (act.textContent || '').length;
            if (len !== rec.lastActiveLen) {
              rec.lastActiveLen = len;
              rec.typingFrames++;
            }
          }
          if (code.querySelector('.l.ligne-ecrite')) rec.sawLigneEcrite = true;
          if (code.querySelector('.curseur')) rec.sawCaret = true;
        }
        if (cur) {
          if (cur.classList.contains('pret')) rec.sawCursorPret = true;
          if (cur.classList.contains('tape')) rec.sawCursorTape = true;
        }
      };
      const obs = new MutationObserver(sample);
      if (grid) obs.observe(grid, { subtree: true, childList: true, attributes: true, characterData: true });
      window.__multiAnimObs = obs;
      window.__multiAnimRec = rec;
      return true;
    })()`);
    await callMcpTool(mcpA.port, mcpA.token, 'edit_file', {
      path: 'main.js',
      old_text: 'const speed = 42;',
      new_text: 'const speed = 99;\nconst turbo = 1;',
    });
    const multiAnimDone = await waitFor(async () => {
      const st = await cdp.evalJson(`(() => {
        const tile = document.querySelector('.multi-tile[data-port="${mcpA.port}"]');
        const code = tile?.querySelector('.multi-tile-code');
        return {
          html: code?.innerHTML || '',
          inFrappe: code?.classList.contains('en-frappe') || false,
          leftoverAEcrire: code ? code.querySelectorAll('.l.a-ecrire').length : -1,
          rec: window.__multiAnimRec || null,
        };
      })()`);
      return !st.inFrappe && st.html.includes('99') && st.html.includes('turbo') && st.html.includes('diff-seg-add') ? st : null;
    }, 10000, 120);
    await cdp.evalJson(`(() => { window.__multiAnimObs?.disconnect(); delete window.__multiAnimObs; return true; })()`);
    const mRec = multiAnimDone.rec || {};
    ok(
      '4a. Studio Multi plays full live edit animation on mounted tile (efface, en-frappe, progressive typing, caret, ligne-ecrite, tile cursor)',
      mRec.sawEnFrappe &&
        mRec.sawEfface &&
        mRec.sawLigneActive &&
        mRec.sawLigneEcrite &&
        mRec.sawCaret &&
        mRec.sawCursorPret &&
        mRec.sawCursorTape &&
        mRec.typingFrames >= 2 &&
        multiAnimDone.leftoverAEcrire === 0,
      JSON.stringify({ mRec, leftoverAEcrire: multiAnimDone.leftoverAEcrire })
    );

    // 4a2. Studio Multi Active-filter wake-up: an idle/unmounted tile that receives a live edit must mount AND animate (not drop animQueue)
    await cdp.evalJson(`(() => {
      const actifsBtn = document.querySelector('#studio-multi-actifs');
      if (actifsBtn && actifsBtn.getAttribute('aria-pressed') !== 'true') actifsBtn.click();
      for (const st of multiStates.values()) st.lastEventTs = Date.now() - 120000;
      rendreGrilleMulti(false);
      const grid = document.querySelector('#studio-multi-grid');
      const rec = {
        sawEnFrappe: false,
        sawLigneActive: false,
        sawLigneEcrite: false,
        sawCursorPret: false,
        typingFrames: 0,
        lastActiveLen: -1,
      };
      const sample = () => {
        const tile = grid?.querySelector('.multi-tile[data-port="${mcpB.port}"]');
        if (!tile) return;
        const code = tile.querySelector('.multi-tile-code');
        const cur = tile.querySelector('.agent-curseur');
        if (code) {
          if (code.classList.contains('en-frappe')) rec.sawEnFrappe = true;
          const act = code.querySelector('.l.ligne-active');
          if (act) {
            rec.sawLigneActive = true;
            const len = (act.textContent || '').length;
            if (len !== rec.lastActiveLen) {
              rec.lastActiveLen = len;
              rec.typingFrames++;
            }
          }
          if (code.querySelector('.l.ligne-ecrite')) rec.sawLigneEcrite = true;
        }
        if (cur && cur.classList.contains('pret')) rec.sawCursorPret = true;
      };
      const obs = new MutationObserver(sample);
      if (grid) obs.observe(grid, { subtree: true, childList: true, attributes: true, characterData: true });
      window.__wakeAnimObs = obs;
      window.__wakeAnimRec = rec;
      return true;
    })()`);
    await callMcpTool(mcpB.port, mcpB.token, 'edit_file', {
      path: 'app.py',
      old_text: '    return "beta"',
      new_text: '    return "beta-live"\n    # animated wake-up',
    });
    const wakeAnimDone = await waitFor(async () => {
      const st = await cdp.evalJson(`(() => {
        const tile = document.querySelector('.multi-tile[data-port="${mcpB.port}"]');
        const code = tile?.querySelector('.multi-tile-code');
        return {
          mounted: Boolean(tile),
          html: code?.innerHTML || '',
          text: code?.textContent || '',
          inFrappe: code?.classList.contains('en-frappe') || false,
          rec: window.__wakeAnimRec || null,
        };
      })()`);
      return st.mounted && !st.inFrappe && st.text.includes('beta-live') && st.html.includes('diff-seg-add') ? st : null;
    }, 10000, 120);
    await cdp.evalJson(`(() => {
      window.__wakeAnimObs?.disconnect();
      delete window.__wakeAnimObs;
      const actifsBtn = document.querySelector('#studio-multi-actifs');
      if (actifsBtn && actifsBtn.getAttribute('aria-pressed') === 'true') actifsBtn.click();
      return true;
    })()`);
    await sleep(150);
    const wRec = wakeAnimDone.rec || {};
    ok(
      '4a2. Studio Multi Active-filter wake-up mounts idle tile and plays live typing animation instead of dropping animQueue',
      wakeAnimDone.mounted &&
        wRec.sawEnFrappe &&
        wRec.sawLigneActive &&
        wRec.sawLigneEcrite &&
        wRec.sawCursorPret &&
        wRec.typingFrames >= 2,
      JSON.stringify({ wakeAnimDone: { mounted: wakeAnimDone.mounted, wRec } })
    );

    // 4b. Studio Multi toolbar buttons end-to-end: Active filter (initial activity + empty geometry reset + restore), layouts, columns, reset
    const multiToolbarRes = await cdp.evalJson(`(async () => {
      const wait = ms => new Promise(r => setTimeout(r, ms));
      const actifsBtn = document.querySelector('#studio-multi-actifs');
      const grid = document.querySelector('#studio-multi-grid');
      if (!actifsBtn || !grid) return { ok: false, reason: 'missing elements' };

      // Toggle Active ON: proj-beta was edited in Step 4a2 (<60s), proj-alpha is idle -> should filter to 1 tile
      actifsBtn.click();
      await wait(120);
      const activeOnPressed = actifsBtn.getAttribute('aria-pressed') === 'true';
      const activeOnTiles = grid.querySelectorAll(':scope > .multi-tile').length;
      const activeOnHasBeta = (grid.textContent || '').includes('proj-beta');

      // Simulate 60s expiration on all multiStates -> should show .studio-multi-vide AND reset grid geometry
      for (const st of multiStates.values()) st.lastEventTs = Date.now() - 120000;
      rendreGrilleMulti(false);
      await wait(80);
      const emptyVisible = Boolean(grid.querySelector('.studio-multi-vide'));
      const emptyCols = grid.style.getPropertyValue('--multi-cols').trim();
      const emptyNoScroll = !grid.classList.contains('multi-scroll') && !grid.classList.contains('multi-scroll-x');

      // Toggle Active OFF -> restores both tiles
      actifsBtn.click();
      await wait(120);
      const activeOffPressed = actifsBtn.getAttribute('aria-pressed') === 'false';
      const activeOffTiles = grid.querySelectorAll(':scope > .multi-tile').length;

      // Exercise layout buttons (cols -> rows -> grid), column picker (1 -> reset)
      document.querySelector('[data-multi-layout="cols"]')?.click();
      await wait(80);
      const colsPressed = document.querySelector('[data-multi-layout="cols"]')?.getAttribute('aria-pressed') === 'true';
      document.querySelector('[data-multi-layout="rows"]')?.click();
      await wait(80);
      const rowsPressed = document.querySelector('[data-multi-layout="rows"]')?.getAttribute('aria-pressed') === 'true';
      document.querySelector('[data-multi-layout="grid"]')?.click();
      await wait(80);
      document.querySelector('[data-multi-cols="1"]')?.click();
      await wait(80);
      const col1Pressed = document.querySelector('[data-multi-cols="1"]')?.getAttribute('aria-pressed') === 'true';
      const resetShown = document.querySelector('#studio-multi-reset')?.hidden === false;
      document.querySelector('#studio-multi-reset')?.click();
      await wait(80);
      const resetConfirmShown = document.querySelector('#bandeau-confirm')?.hidden === false;
      document.querySelector('#btn-confirm-cancel')?.click();
      await wait(60);
      const resetKeptAfterCancel = document.querySelector('#studio-multi-reset')?.hidden === false && document.querySelector('[data-multi-cols="1"]')?.getAttribute('aria-pressed') === 'true';
      document.querySelector('#studio-multi-reset')?.click();
      await wait(80);
      document.querySelector('#btn-confirm-ok')?.click();
      await wait(80);
      const resetHiddenAfter = document.querySelector('#studio-multi-reset')?.hidden === true;
      const autoColRestored = document.querySelector('[data-multi-cols="auto"]')?.getAttribute('aria-pressed') === 'true';

      return {
        activeOnPressed, activeOnTiles, activeOnHasBeta,
        emptyVisible, emptyCols, emptyNoScroll,
        activeOffPressed, activeOffTiles,
        colsPressed, rowsPressed, col1Pressed, resetShown, resetConfirmShown, resetKeptAfterCancel, resetHiddenAfter, autoColRestored
      };
    })()`);
    ok(
      '4b. Studio Multi toolbar (Active filter, 60s expiry empty-state geometry reset, layouts, columns, reset) works end-to-end',
      multiToolbarRes.activeOnPressed &&
        multiToolbarRes.activeOnTiles === 1 &&
        multiToolbarRes.activeOnHasBeta &&
        multiToolbarRes.emptyVisible &&
        multiToolbarRes.emptyCols === '1' &&
        multiToolbarRes.emptyNoScroll &&
        multiToolbarRes.activeOffPressed &&
        multiToolbarRes.activeOffTiles === 2 &&
        multiToolbarRes.colsPressed &&
        multiToolbarRes.rowsPressed &&
        multiToolbarRes.col1Pressed &&
        multiToolbarRes.resetShown &&
        multiToolbarRes.resetConfirmShown &&
        multiToolbarRes.resetKeptAfterCancel &&
        multiToolbarRes.resetHiddenAfter &&
        multiToolbarRes.autoColRestored,
      JSON.stringify(multiToolbarRes)
    );

    // 4b2. Vague 3B: Studio Multi Controls target switcher, isolated permissions/KPIs/Copy URL, and tile parity controls
    await callMcpTool(mcpB.port, mcpB.token, 'plan_manage', {
      action: 'set',
      goal: 'Ship Multi parity',
      steps: [
        { id: 's1', title: 'Audit controls', status: 'done' },
        { id: 's2', title: 'Verify copy URL', status: 'in_progress' }
      ]
    });
    await waitFor(async () => {
      return await cdp.evalJson(`(() => {
        const tileB = document.querySelector('#studio-multi-grid .multi-tile[data-port="${mcpB.port}"]');
        const btn = tileB?.querySelector('.multi-tile-plan');
        return Boolean(btn && !btn.hidden && (btn.textContent || '').includes('1/2'));
      })()`);
    }, 10000, 150);

    const multiControlsRes = await cdp.evalJson(`(async () => {
      const wait = ms => new Promise(r => setTimeout(r, ms));
      const portA = ${mcpA.port};
      const portB = ${mcpB.port};
      const origWriteText = navigator.clipboard && navigator.clipboard.writeText ? navigator.clipboard.writeText.bind(navigator.clipboard) : null;
      const copiedLog = [];
      if (navigator.clipboard) {
        Object.defineProperty(navigator.clipboard, 'writeText', {
          configurable: true,
          value: async txt => { copiedLog.push(String(txt)); }
        });
      }
      try {
        // Open Controls drawer in Multi mode
        document.querySelector('#studio-seance-btn')?.click();
        await wait(140);
        const multiBarVisible = document.querySelector('#seance-multi-bar')?.hidden === false;
        const chipsCount = document.querySelectorAll('#seance-multi-chips .seance-target-chip').length;

        // Target proj-alpha explicitly
        document.querySelector('#seance-multi-chips .seance-target-chip[data-target-port="' + portA + '"]')?.click();
        await wait(150);
        const alphaFolder = document.querySelector('#kpi-dossier')?.textContent?.trim() || '';
        const alphaMode = document.querySelector('#kpi-mode')?.textContent?.trim() || '';
        const alphaPermsTitle = document.querySelector('#seance-perms-titre')?.textContent?.trim() || '';
        const alphaCopyBtn = document.querySelector('#kpi-copier-lien');
        const alphaCopyLabel = alphaCopyBtn?.textContent?.trim() || '';
        const alphaCopyTitle = alphaCopyBtn?.title || '';
        const alphaCopyUrl = alphaCopyBtn?.dataset?.copyUrl || '';
        alphaCopyBtn?.click();
        await wait(180);
        const copiedAlpha = copiedLog[copiedLog.length - 1] || '';

        // Toggle Read-only ON for proj-alpha only
        const roCheck = document.querySelector('#mcp-lecture');
        if (roCheck && !roCheck.checked) {
          roCheck.click();
          await wait(350);
        }
        const alphaRoAfter = Boolean(document.querySelector('#mcp-lecture')?.checked);

        // Switch target to proj-beta -> KPIs, permissions, and Copy URL must switch cleanly
        document.querySelector('#seance-multi-chips .seance-target-chip[data-target-port="' + portB + '"]')?.click();
        await wait(180);
        const betaFolder = document.querySelector('#kpi-dossier')?.textContent?.trim() || '';
        const betaMode = document.querySelector('#kpi-mode')?.textContent?.trim() || '';
        const betaPermsTitle = document.querySelector('#seance-perms-titre')?.textContent?.trim() || '';
        const betaRoState = Boolean(document.querySelector('#mcp-lecture')?.checked);
        const betaCopyBtn = document.querySelector('#kpi-copier-lien');
        const betaCopyLabel = betaCopyBtn?.textContent?.trim() || '';
        const betaCopyTitle = betaCopyBtn?.title || '';
        const betaCopyUrl = betaCopyBtn?.dataset?.copyUrl || '';
        const lenBeforeBetaCopy = copiedLog.length;
        betaCopyBtn?.click();
        for (let i = 0; i < 30 && copiedLog.length === lenBeforeBetaCopy; i++) await wait(50);
        const copiedBeta = copiedLog[copiedLog.length - 1] || '';

        // Copy all links button
        document.querySelector('#kpi-copier-tous-liens')?.click();
        await wait(140);
        const copiedAll = copiedLog[copiedLog.length - 1] || '';

        // Restore proj-alpha readOnly back to false
        document.querySelector('#seance-multi-chips .seance-target-chip[data-target-port="' + portA + '"]')?.click();
        await wait(150);
        const alphaRoPersisted = Boolean(document.querySelector('#mcp-lecture')?.checked);
        if (document.querySelector('#mcp-lecture')?.checked) {
          document.querySelector('#mcp-lecture').click();
          await wait(300);
        }
        document.querySelector('#studio-seance-fermer')?.click();
        await wait(100);

        // Tile parity: quick Controls button on proj-beta opens drawer directly on proj-beta
        const tileB = document.querySelector('#studio-multi-grid .multi-tile[data-port="' + portB + '"]');
        const tileA = document.querySelector('#studio-multi-grid .multi-tile[data-port="' + portA + '"]');
        tileB?.querySelector('.multi-controls-btn')?.click();
        await wait(140);
        const quickCtrlOpenedBeta = document.querySelector('#studio-seance-drawer')?.hidden === false &&
          (document.querySelector('#kpi-dossier')?.textContent?.trim() || '') === 'proj-beta';
        document.querySelector('#studio-seance-fermer')?.click();
        await wait(100);

        // Tile parity: interactive plan popover on proj-beta
        tileB?.querySelector('.multi-tile-plan')?.click();
        await wait(80);
        const planPop = tileB?.querySelector('.multi-tile-plan-pop');
        const tilePlanPopOk = Boolean(planPop && !planPop.hidden && (planPop.textContent || '').includes('Verify copy URL'));
        window.__escDbg = ['#bandeau-confirm','#modal-factory-reset','#modal-palette','#modal-renommer','#modal-supprimer-projet','#modal-doctor','#modal-changelog','#modal-guide','#modal-sans-bac','#modal-raccourcis','#studio-seance-drawer','.perm-more-pop:not([hidden])','#proj-regles-pop','#instances-menu-pop','#sessions-pilules .sessions-menu-pop','#studio-menu-pop','#film-modal','#ed-recherche'].filter(s => { const el = document.querySelector(s); return el && !el.hidden; });
        window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
        await wait(60);
        const tilePlanClosedEsc = Boolean(planPop && planPop.hidden);

        // Tile parity: temporary zoom focus + Escape exit
        tileB?.querySelector('.multi-zoom-btn')?.click();
        await wait(100);
        const grid = document.querySelector('#studio-multi-grid');
        const zoomedOn = Boolean(grid?.classList.contains('multi-zoomed') && tileB?.classList.contains('tile-zoomed') && tileA?.offsetWidth === 0);
        window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
        await wait(100);
        const zoomedOff = Boolean(!grid?.classList.contains('multi-zoomed') && !tileB?.classList.contains('tile-zoomed') && tileA?.offsetWidth > 0);

        // Tile parity: quick tile filter input
        const filterInp = document.querySelector('#studio-multi-filter');
        filterInp.value = 'beta';
        filterInp.dispatchEvent(new Event('input', { bubbles: true }));
        await wait(80);
        const filterBetaTiles = grid.querySelectorAll(':scope > .multi-tile').length;
        const filterBetaOnly = (grid.textContent || '').includes('proj-beta') && !(grid.textContent || '').includes('proj-alpha');
        filterInp.value = '';
        filterInp.dispatchEvent(new Event('input', { bubbles: true }));
        await wait(80);
        const filterRestoredTiles = grid.querySelectorAll(':scope > .multi-tile').length;

        return {
          multiBarVisible, chipsCount,
          alphaFolder, alphaMode, alphaPermsTitle, alphaCopyLabel, alphaCopyTitle, alphaCopyUrl, copiedAlpha, alphaRoAfter, alphaRoPersisted,
          betaFolder, betaMode, betaPermsTitle, betaRoState, betaCopyLabel, betaCopyTitle, betaCopyUrl, copiedBeta,
          copiedAll,
          quickCtrlOpenedBeta, tilePlanPopOk, tilePlanClosedEsc,
          zoomedOn, zoomedOff,
          filterBetaTiles, filterBetaOnly, filterRestoredTiles
        };
      } finally {
        if (navigator.clipboard && origWriteText) {
          Object.defineProperty(navigator.clipboard, 'writeText', { configurable: true, value: origWriteText });
        }
      }
    })()`);
      const checks4b2 = {
        multiBarVisible: multiControlsRes.multiBarVisible,
        chipsCount: multiControlsRes.chipsCount === 2,
        alphaFolder: multiControlsRes.alphaFolder === 'proj-alpha',
        alphaMode: multiControlsRes.alphaMode.includes(`:${mcpA.port}`),
        alphaPermsTitle: multiControlsRes.alphaPermsTitle.includes('proj-alpha'),
        alphaCopyLabel: multiControlsRes.alphaCopyLabel.includes('proj-alpha'),
        alphaCopyUrl: multiControlsRes.alphaCopyUrl.includes(`:${mcpA.port}/`) && !multiControlsRes.alphaCopyUrl.includes(`:${mcpB.port}/`),
        copiedAlpha: multiControlsRes.copiedAlpha.includes(`:${mcpA.port}/`),
        alphaRoAfter: multiControlsRes.alphaRoAfter === true,
        alphaRoPersisted: multiControlsRes.alphaRoPersisted === true,
        betaFolder: multiControlsRes.betaFolder === 'proj-beta',
        betaMode: multiControlsRes.betaMode.includes(`:${mcpB.port}`),
        betaPermsTitle: multiControlsRes.betaPermsTitle.includes('proj-beta'),
        betaRoState: multiControlsRes.betaRoState === false,
        betaCopyLabel: multiControlsRes.betaCopyLabel.includes('proj-beta'),
        betaCopyUrl: multiControlsRes.betaCopyUrl.includes(`:${mcpB.port}/`) && !multiControlsRes.betaCopyUrl.includes(`:${mcpA.port}/`),
        copiedBeta: multiControlsRes.copiedBeta.includes(`:${mcpB.port}/`),
        copiedAll: multiControlsRes.copiedAll.includes(`:${mcpA.port}/`) && multiControlsRes.copiedAll.includes(`:${mcpB.port}/`),
        quickCtrlOpenedBeta: multiControlsRes.quickCtrlOpenedBeta,
        tilePlanPopOk: multiControlsRes.tilePlanPopOk,
        tilePlanClosedEsc: multiControlsRes.tilePlanClosedEsc,
        zoomedOn: multiControlsRes.zoomedOn,
        zoomedOff: multiControlsRes.zoomedOff,
        filterBetaTiles: multiControlsRes.filterBetaTiles === 1,
        filterBetaOnly: multiControlsRes.filterBetaOnly,
        filterRestoredTiles: multiControlsRes.filterRestoredTiles === 2,
      };
      const failed4b2 = Object.entries(checks4b2).filter(([, v]) => !v).map(([k]) => k);
    ok(
      '4b2. Studio Multi Controls target switcher (proj-alpha <-> proj-beta), isolated permissions/KPIs/Copy URL, Copy all links & tile parity controls work end-to-end',
      failed4b2.length === 0,
      failed4b2.length ? `failed=${JSON.stringify(failed4b2)} vals=${JSON.stringify(Object.fromEntries(failed4b2.map(k => [k, multiControlsRes[k]])))} dbg=${JSON.stringify(await cdp.evalJson('window.__escDbg'))}` : 'ok'
    );

    // 4b3. Vague 3B parity gaps: tile Undo all, Multi keyboard shortcuts target the tile, drawer session rename/filter target the
    // selected project, IDE toggle from Multi opens the selected project in Solo.
    await callMcpTool(mcpB.port, mcpB.token, 'write_file', { path: 'undo-a.txt', content: 'a\n' });
    await callMcpTool(mcpB.port, mcpB.token, 'write_file', { path: 'undo-b.txt', content: 'b\n' });
    await waitFor(async () => cdp.evalJson(`(() => {
      const st = multiStates.get(${mcpB.port});
      return Boolean(st && [...st.files.values()].filter(f => f.etat !== 'r' && f.changeId).length >= 2);
    })()`), 10000, 150);
    const parityRes = await cdp.evalJson(`(async () => {
      const wait = ms => new Promise(r => setTimeout(r, ms));
      const portA = ${mcpA.port}, portB = ${mcpB.port};
      const out = {};
      const tileA = document.querySelector('#studio-multi-grid .multi-tile[data-port="' + portA + '"]');
      const tileB = document.querySelector('#studio-multi-grid .multi-tile[data-port="' + portB + '"]');
      // Undo all from tile B (confirmation banner, then files reverted on disk)
      const undoAll = tileB?.querySelector('.multi-undo-all-btn');
      out.undoAllVisible = Boolean(undoAll && !undoAll.hidden && !undoAll.disabled);
      undoAll?.click();
      await wait(80);
      out.undoAllConfirmShown = document.querySelector('#bandeau-confirm')?.hidden === false;
      document.querySelector('#btn-confirm-ok')?.click();
      await wait(900);
      // Keyboard shortcuts in Multi target the selected tile (A), not the hidden Solo editor
      tileA?.click();
      await wait(80);
      const refsA = multiTileEls.get(portA), refsB = multiTileEls.get(portB);
      const stA = multiStates.get(portA);
      const soloModeBefore = modeEditeur;
      let nextHunkClicks = 0;
      refsA.bNextHunk.addEventListener('click', () => { nextHunkClicks++; });
      const key = (k, o = {}) => window.dispatchEvent(new KeyboardEvent('keydown', Object.assign({ key: k, bubbles: true, cancelable: true }, o)));
      key('f', { ctrlKey: true });
      await wait(60);
      out.ctrlFOpensTileFind = refsA.edFindBar.hidden === false && refsB.edFindBar.hidden === true && document.querySelector('#ed-recherche').hidden === true;
      refsA.edFindBar.hidden = true;
      // Hunk navigation only exists in diff mode: run Alt+Down before toggling the mode
      if (stA.editorMode === 'code') refsA.bDiff.click();
      await wait(60);
      out.tileHunkBtnEnabled = !refsA.bNextHunk.disabled;
      key('ArrowDown', { altKey: true });
      await wait(40);
      out.altDownTileHunk = nextHunkClicks === 1;
      const modeBeforeAltD = stA.editorMode || 'diff';
      key('d', { altKey: true });
      await wait(60);
      out.altDTogglesTile = (stA.editorMode || 'diff') !== modeBeforeAltD && modeEditeur === soloModeBefore;
      key('d', { altKey: true });
      await wait(40);
      // Drawer sessions target the selected project (B): rename sends B's port, filter opens B in Solo filtered
      const sentBodies = [];
      const origFetch = window.fetch;
      window.fetch = (u, o) => { if (String(u).includes('session-title')) sentBodies.push(o && o.body ? JSON.parse(o.body) : {}); return origFetch(u, o); };
      const origPrompt = window.prompt;
      window.prompt = () => 'Beta chat';
      try {
        selectionnerCibleSeanceMulti(portB, { openDrawer: true });
        await wait(500);
        const row = document.querySelector('#mcp-sessions .session-row');
        out.drawerHasSessions = Boolean(row);
        row?.querySelector('.session-row-actions .mini-ico')?.click();
        await wait(60);
        out.renameTargetsB = sentBodies.length === 1 && sentBodies[0].port === portB;
        const filterBtn = row?.querySelector('.session-row-filter');
        out.filterLabelSolo = Boolean(filterBtn) && (filterBtn.textContent || '').trim() === t('ui.session.filter_in_solo');
        filterBtn?.click();
        for (let i = 0; i < 30 && !(!vueMultiActive && instancePort === portB && Boolean(sessionFiltre)); i++) await wait(60);
        out.filterOpensSoloB = !vueMultiActive && instancePort === portB && Boolean(sessionFiltre);
      } finally {
        window.fetch = origFetch;
        window.prompt = origPrompt;
      }
      sessionFiltre = '';
      resetVueStudio();
      document.querySelector('#studio-seance-fermer')?.click();
      // IDE toggle from Multi: enabled, opens the selected project (A) in Solo with IDE on
      document.querySelector('#studio-vue-multi')?.click();
      await wait(400);
      selectionnerCibleSeanceMulti(portA);
      const ideCb = document.querySelector('#toggle-ide-mode');
      out.ideEnabledInMulti = Boolean(ideCb) && !ideCb.disabled;
      if (ideCb && !ideCb.disabled) { ideCb.checked = true; ideCb.dispatchEvent(new Event('change', { bubbles: true })); }
      for (let i = 0; i < 30 && !(!vueMultiActive && instancePort === portA && document.querySelector('#zone-studio')?.classList.contains('ide-actif')); i++) await wait(60);
      out.ideOpensSoloA = !vueMultiActive && instancePort === portA && document.querySelector('#zone-studio')?.classList.contains('ide-actif');
      if (ideCb && ideCb.checked) { ideCb.checked = false; ideCb.dispatchEvent(new Event('change', { bubbles: true })); }
      await wait(150);
      return out;
    })()`);
    parityRes.undoAllFilesReverted = !fs.existsSync(path.join(projB, 'undo-a.txt')) && !fs.existsSync(path.join(projB, 'undo-b.txt'));
    const failed4b3 = Object.entries(parityRes).filter(([, v]) => !v).map(([k]) => k);
    ok(
      '4b3. Studio Multi parity: tile Undo all, Ctrl+F/Alt+D/Alt+Down on selected tile, drawer session rename/filter on selected project, IDE from Multi',
      failed4b3.length === 0,
      failed4b3.length ? `failed=${JSON.stringify(failed4b3)}` : 'ok'
    );
    // Opt-in visual proof: Multi view with the Controls drawer open on proj-beta, saved at half scale.
    if (process.env.QA_CAPTURE_DIR) {
      await cdp.evalJson(`(async () => {
        document.querySelector('#studio-vue-multi')?.click();
        await new Promise(r => setTimeout(r, 500));
        selectionnerCibleSeanceMulti(${mcpB.port}, { openDrawer: true });
        await new Promise(r => setTimeout(r, 500));
        return true;
      })()`);
      const shot = await cdp.send('Page.captureScreenshot', { format: 'png', clip: { x: 0, y: 0, width: 1280, height: 860, scale: 0.5 } });
      fs.mkdirSync(process.env.QA_CAPTURE_DIR, { recursive: true });
      fs.writeFileSync(path.join(process.env.QA_CAPTURE_DIR, 'multi-controles.png'), Buffer.from(shot.data, 'base64'));
      await cdp.evalJson(`(() => { document.querySelector('#studio-seance-fermer')?.click(); return true; })()`);
    }

    await cdp.evalJson(`(() => { document.querySelector('#studio-vue-solo')?.click(); return true; })()`);
    await sleep(150);

    // 4c. Studio Solo toolbar controls end-to-end (Controls drawer, Display menu, pane toggles, IDE mode)
    const soloControlsRes = await cdp.evalJson(`(async () => {
      const wait = ms => new Promise(r => setTimeout(r, ms));
      const seanceBtn = document.querySelector('#studio-seance-btn');
      const seanceDrawer = document.querySelector('#studio-seance-drawer');
      seanceBtn?.click();
      await wait(100);
      const drawerOpened = seanceDrawer?.hidden === false && seanceBtn?.getAttribute('aria-expanded') === 'true';
      seanceBtn?.click();
      await wait(100);
      const drawerClosed = seanceDrawer?.hidden === true;

      const menuBtn = document.querySelector('#studio-menu-btn');
      const menuPop = document.querySelector('#studio-menu-pop');
      menuBtn?.click();
      await wait(100);
      const menuOpened = menuPop?.hidden === false;

      const toggleArbre = document.querySelector('#toggle-arbre');
      const prevArbre = toggleArbre?.getAttribute('aria-pressed');
      toggleArbre?.click();
      await wait(80);
      const arbreToggled = toggleArbre?.getAttribute('aria-pressed') !== prevArbre;
      toggleArbre?.click();
      await wait(80);

      const toggleTerm = document.querySelector('#toggle-terminal');
      const prevTerm = toggleTerm?.getAttribute('aria-pressed');
      toggleTerm?.click();
      await wait(80);
      const termToggled = toggleTerm?.getAttribute('aria-pressed') !== prevTerm;
      toggleTerm?.click();
      await wait(80);

      const toggleFil = document.querySelector('#toggle-fil');
      const prevFil = toggleFil?.getAttribute('aria-pressed');
      toggleFil?.click();
      await wait(80);
      const filToggled = toggleFil?.getAttribute('aria-pressed') !== prevFil;
      toggleFil?.click();
      await wait(80);

      menuBtn?.click();
      await wait(80);
      const menuClosed = menuPop?.hidden === true;
      return { drawerOpened, drawerClosed, menuOpened, arbreToggled, termToggled, filToggled, menuClosed };
    })()`);
    ok(
      '4c. Studio Solo controls (Controls drawer, Display menu, Files/Terminal/Inspector pane toggles) work end-to-end',
      soloControlsRes.drawerOpened &&
        soloControlsRes.drawerClosed &&
        soloControlsRes.menuOpened &&
        soloControlsRes.arbreToggled &&
        soloControlsRes.termToggled &&
        soloControlsRes.filToggled &&
        soloControlsRes.menuClosed,
      JSON.stringify(soloControlsRes)
    );

    // 4d. Strict geometric anchor stability: Solo <-> Multi, Controls & Display must NOT move key buttons (> 1px)
    const anchorRes = await cdp.evalJson(`(async () => {
      const wait = ms => new Promise(r => setTimeout(r, ms));
      const ids = ['#studio-vue-solo', '#studio-vue-multi', '#studio-seance-btn', '#studio-menu-btn'];
      const snap = () => Object.fromEntries(ids.map(sel => {
        const el = document.querySelector(sel);
        const r = el ? el.getBoundingClientRect() : null;
        return [sel, r ? { x: r.x, y: r.y, w: r.width, h: r.height } : null];
      }));
      const diffs = (a, b) => ids.map(sel => {
        const ra = a[sel], rb = b[sel];
        if (!ra || !rb || ra.w <= 0 || rb.w <= 0) return { sel, ok: false, dx: 999, dy: 999 };
        const dx = Math.abs(ra.x - rb.x);
        const dy = Math.abs(ra.y - rb.y);
        return { sel, ok: dx <= 1 && dy <= 1, dx: Number(dx.toFixed(2)), dy: Number(dy.toFixed(2)) };
      });
      document.querySelector('#studio-vue-solo')?.click();
      await wait(160);
      const beforeSolo = snap();
      document.querySelector('#studio-vue-multi')?.click();
      await wait(180);
      const inMulti = snap();
      const soloToMulti = diffs(beforeSolo, inMulti);
      document.querySelector('#studio-vue-solo')?.click();
      await wait(180);
      const backSolo = snap();
      const multiToSolo = diffs(inMulti, backSolo);
      document.querySelector('#studio-seance-btn')?.click();
      await wait(120);
      const withControls = snap();
      const controlsDiff = diffs(backSolo, withControls);
      document.querySelector('#studio-seance-btn')?.click();
      await wait(100);
      document.querySelector('#studio-menu-btn')?.click();
      await wait(120);
      const withDisplay = snap();
      const displayDiff = diffs(backSolo, withDisplay);
      document.querySelector('#studio-menu-btn')?.click();
      await wait(80);
      return {
        allOk: [...soloToMulti, ...multiToSolo, ...controlsDiff, ...displayDiff].every(d => d.ok),
        soloToMulti,
        multiToSolo,
        controlsDiff,
        displayDiff,
      };
    })()`);
    ok(
      '4d. Studio topbar key buttons (#studio-vue-solo, #studio-vue-multi, #studio-seance-btn, #studio-menu-btn) never shift (>1px) on Solo <-> Multi, Controls or Display',
      anchorRes.allOk,
      JSON.stringify(anchorRes)
    );

    // 5. Integrate tab (lazy ES module /modules/integrate.js) + 4 sub-tabs + translated labels
    await cdp.evalJson(`(() => { document.querySelector('[data-onglet="integrer"]')?.click(); return true; })()`);
    const integrateRes = await waitFor(async () => {
      const tabs = await cdp.evalJson(`document.querySelectorAll('#integrer-blocs .integrer-cat-btn').length`);
      return tabs >= 4 ? tabs : null;
    }, 8000, 150);
    const subTabCounts = [];
    for (let idx = 0; idx < 4; idx++) {
      const info = await cdp.evalJson(`(async () => {
        const btns = [...document.querySelectorAll('#integrer-blocs .integrer-cat-btn')];
        btns[${idx}]?.click();
        await new Promise(r => setTimeout(r, 140));
        const txt = (document.querySelector('#integrer-blocs')?.textContent || '').trim();
        return { idx: ${idx}, selected: btns[${idx}]?.getAttribute('aria-selected'), bodyLen: txt.length, hasRawKey: /ui\.integrate\./.test(txt) };
      })()`);
      subTabCounts.push(info);
    }
    ok(
      '5. Integrate tab lazy-loads /modules/integrate.js and renders all 4 sub-tabs with translated labels',
      integrateRes >= 4 && subTabCounts.every(s => s.selected === 'true' && s.bodyLen > 40 && !s.hasRawKey),
      JSON.stringify({ integrateRes, subTabCounts })
    );

    // 5b. AI Studio & Gemini Web 4-step layout + editable Max Consecutive Turns (custom 37, presets 50 & ∞, persistence via aistudio-prefs)
    const maxTurnsRes = await cdp.evalJson(`(async () => {
      const wait = ms => new Promise(r => setTimeout(r, ms));
      const catBtns = [...document.querySelectorAll('#integrer-blocs .integrer-cat-btn')];
      catBtns[1]?.click();
      await wait(220);

      const stepsCount = document.querySelectorAll('#integrer-blocs .ais-step[data-ais-step]').length;
      const surfaceCards = document.querySelectorAll('#integrer-blocs .ais-launch-card').length;
      const surfacePts = document.querySelectorAll('#integrer-blocs .ais-surface-pts li').length;
      const advDetailsClosed = [...document.querySelectorAll('#integrer-blocs [data-ais-step="4"] details')].every(d => !d.open);
      const presetVals = [...document.querySelectorAll('#integrer-blocs [data-turns-preset]')].map(b => b.dataset.turnsPreset);

      const getStatusTurns = async () => { const j = await api('aistudio/status'); return j && j.bridgeSettings ? j.bridgeSettings.maxConsecutiveTurns : null; };

      const inp = document.querySelector('#integrer-blocs input[data-role="max-turns-input"]');
      if (!inp) return { ok: false, reason: 'missing max-turns-input' };

      // 1. Direct custom entry: 37 + Enter
      inp.focus();
      inp.value = '37';
      inp.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
      inp.dispatchEvent(new Event('blur', { bubbles: true }));
      await wait(260);
      const afterCustomUi = inp.value;
      const afterCustomApi = await getStatusTurns();

      // 2. Quick preset click: 50
      document.querySelector('#integrer-blocs [data-turns-preset="50"]')?.click();
      await wait(260);
      const after50Ui = inp.value;
      const after50Pressed = document.querySelector('#integrer-blocs [data-turns-preset="50"]')?.getAttribute('aria-pressed');
      const after50Api = await getStatusTurns();

      // 3. Quick preset click: ∞ (0)
      document.querySelector('#integrer-blocs [data-turns-preset="0"]')?.click();
      await wait(260);
      const afterInfUi = inp.value;
      const afterInfPressed = document.querySelector('#integrer-blocs [data-turns-preset="0"]')?.getAttribute('aria-pressed');
      const afterInfApi = await getStatusTurns();

      // 4. Set custom 37 again and verify persistence across sub-tab reload
      inp.focus();
      inp.value = '37';
      inp.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
      inp.dispatchEvent(new Event('blur', { bubbles: true }));
      for (let i = 0; i < 25; i++) {
        await wait(60);
        if (await getStatusTurns() === 37) break;
      }
      catBtns[0]?.click();
      await wait(140);
      catBtns[1]?.click();
      let reloadedInp = null;
      for (let i = 0; i < 30; i++) {
        await wait(60);
        reloadedInp = document.querySelector('#integrer-blocs input[data-role="max-turns-input"]');
        if (reloadedInp && reloadedInp.value === '37') break;
      }
      const persistedUi = reloadedInp ? reloadedInp.value : null;

      return {
        stepsCount,
        surfaceCards,
        surfacePts,
        advDetailsClosed,
        presetVals,
        afterCustomUi,
        afterCustomApi,
        after50Ui,
        after50Pressed,
        after50Api,
        afterInfUi,
        afterInfPressed,
        afterInfApi,
        persistedUi,
      };
    })()`);
    ok(
      '5b. AI Studio & Gemini Web 4-step layout + editable Max Consecutive Turns (37, presets 50/∞, aistudio-prefs persistence)',
      maxTurnsRes.stepsCount === 4 &&
        maxTurnsRes.surfaceCards === 2 &&
        maxTurnsRes.surfacePts >= 6 &&
        maxTurnsRes.advDetailsClosed === true &&
        JSON.stringify(maxTurnsRes.presetVals) === JSON.stringify(['8', '15', '25', '50', '100', '0']) &&
        maxTurnsRes.afterCustomUi === '37' &&
        maxTurnsRes.afterCustomApi === 37 &&
        maxTurnsRes.after50Ui === '50' &&
        maxTurnsRes.after50Pressed === 'true' &&
        maxTurnsRes.after50Api === 50 &&
        maxTurnsRes.afterInfUi === '∞' &&
        maxTurnsRes.afterInfPressed === 'true' &&
        maxTurnsRes.afterInfApi === 0 &&
        maxTurnsRes.persistedUi === '37',
      JSON.stringify(maxTurnsRes)
    );

    // 5c. Integrations fixes: updated web AI clients (Mistral Vibe, grok.com/connectors, DeepSeek/Qwen),
    // widget attribute escaping + ReboundEmbed.setWidget() mode switch, and server config validation
    const intFixesRes = await cdp.evalJson(`(async () => {
      const wait = ms => new Promise(r => setTimeout(r, ms));
      const catBtns = [...document.querySelectorAll('#integrer-blocs .integrer-cat-btn')];
      catBtns[0]?.click();
      await wait(160);
      const webCards = [...document.querySelectorAll('#integrer-blocs .integrer-web-card')];
      const webLabels = webCards.map(c => c.querySelector('strong')?.textContent || '');
      const grokHref = webCards.find(c => /grok/i.test(c.textContent || ''))?.querySelector('a')?.href || '';

      // Switch to Widgets tab (index 2), test HTML attribute escaping in <rebound-widget>
      catBtns[2]?.click();
      await wait(180);
      const advDet = document.querySelector('#integrer-blocs details.integrer-details');
      if (advDet) advDet.open = true;
      const grpInp = document.querySelector('#integrer-blocs .integrer-controls input[type="text"]');
      let escapedAttrOk = false;
      if (grpInp) {
        grpInp.value = 'dev" x="1';
        grpInp.dispatchEvent(new Event('input', { bubbles: true }));
        await wait(80);
        const codeTxt = document.querySelector('#integrer-blocs pre.integrer-pre')?.textContent || '';
        escapedAttrOk = codeTxt.includes('group="dev&quot; x=&quot;1"');
        grpInp.value = '';
        grpInp.dispatchEvent(new Event('input', { bubbles: true }));
      }

      // Test embed.js ReboundEmbed.mount().setWidget() switching between modules and single widget
      let embedSwitchOk = false;
      try {
        await new Promise((resolve, reject) => {
          if (window.ReboundEmbed) return resolve();
          const s = document.createElement('script');
          s.src = '/embed.js';
          s.onload = resolve;
          s.onerror = reject;
          document.head.appendChild(s);
        });
        const slot = document.createElement('div');
        slot.style.display = 'none';
        document.body.appendChild(slot);
        const ctrl = window.ReboundEmbed.mount(slot, { modules: 'kpis,activity', token: 'tok' });
        ctrl.setWidget({ widget: 'terminal' });
        const afterSingle = ctrl.url;
        ctrl.setWidget({ modules: 'tree,editor' });
        const afterCompose = ctrl.url;
        ctrl.destroy();
        slot.remove();
        embedSwitchOk =
          afterSingle.includes('widget=terminal') && !afterSingle.includes('modules=') &&
          afterCompose.includes('modules=tree%2Ceditor') && !afterCompose.includes('widget=');
      } catch {}

      return {
        hasMistralVibe: webLabels.includes('Mistral Vibe'),
        hasDeepSeek: webLabels.includes('DeepSeek'),
        hasQwen: webLabels.includes('Qwen'),
        grokConnectorsOk: grokHref.includes('grok.com/connectors'),
        escapedAttrOk,
        embedSwitchOk,
      };
    })()`);
    ok(
      '5c. Integrations fixes: updated web AI clients, escaped widget attrs & ReboundEmbed.setWidget() switching',
      intFixesRes.hasMistralVibe &&
        intFixesRes.hasDeepSeek &&
        intFixesRes.hasQwen &&
        intFixesRes.grokConnectorsOk &&
        intFixesRes.escapedAttrOk &&
        intFixesRes.embedSwitchOk,
      JSON.stringify(intFixesRes)
    );

    // 6. Settings tab, Projects tab, Command Palette
    await cdp.evalJson(`(() => { document.querySelector('[data-onglet="reglages"]')?.click(); return true; })()`);
    const settingsRes = await waitFor(async () => {
      const st = await cdp.evalJson(`({
        visible: document.querySelector('[data-panneau="reglages"]')?.hidden === false,
        inputs: document.querySelectorAll('#reglages-contenu input, #reglages-contenu select, #champs input, #champs select').length
      })`);
      return st.visible && st.inputs >= 10 ? st : null;
    }, 8000, 150);
    const settingsCatsRes = await cdp.evalJson(`(async () => {
      const wait = ms => new Promise(r => setTimeout(r, ms));
      const catBtns = [...document.querySelectorAll('#reglages-nav .reglages-nav-btn[data-reg-cat]')];
      let switched = 0;
      for (const b of catBtns.slice(0, 4)) {
        b.click();
        await wait(60);
        if (b.getAttribute('aria-selected') === 'true') switched++;
      }
      const searchInp = document.querySelector('#filtre-reglages');
      let searchOk = true;
      if (searchInp) {
        searchInp.value = 'port';
        searchInp.dispatchEvent(new Event('input', { bubbles: true }));
        await wait(80);
        document.querySelector('#btn-clear-reglages-search')?.click();
        await wait(60);
        searchOk = searchInp.value === '';
      }
      // Verify redesigned Settings: category header, Notifications card, Ask-mode toggle sync & master-switch disable
      document.querySelector('#reglages-nav .reglages-nav-btn[data-reg-cat="general"]')?.click();
      await wait(80);
      const notifCardVisible = document.querySelector('#carte-notifications')?.hidden === false;
      const catHeadTitle = (document.querySelector('#reglages-cat-title')?.textContent || '').trim();
      const setAsk = document.querySelector('#set-notif-ask');
      const edAsk = document.querySelector('#ed-notif-ask');
      const setMaster = document.querySelector('#set-notif-sound');
      let notifSyncOk = false;
      if (setAsk && edAsk && setMaster) {
        const initAsk = setAsk.checked;
        setAsk.checked = !initAsk;
        setAsk.dispatchEvent(new Event('change', { bubbles: true }));
        await wait(50);
        const syncedToggle = edAsk.checked === !initAsk;
        setMaster.checked = false;
        setMaster.dispatchEvent(new Event('change', { bubbles: true }));
        await wait(50);
        const subDisabledOff = setAsk.disabled === true;
        setMaster.checked = true;
        setMaster.dispatchEvent(new Event('change', { bubbles: true }));
        setAsk.checked = initAsk;
        setAsk.dispatchEvent(new Event('change', { bubbles: true }));
        await wait(50);
        notifSyncOk = syncedToggle && subDisabledOff && setAsk.disabled === false;
      }
      return { totalCats: catBtns.length, switched, searchOk, notifCardVisible, catHeadTitle, notifSyncOk };
    })()`);
    const modalsRes = await cdp.evalJson(`(async () => {
      document.querySelector('[data-onglet="lancer"]')?.click();
      await new Promise(r => setTimeout(r, 100));
      if (typeof window.ouvrirPalette === 'function') window.ouvrirPalette();
      await new Promise(r => setTimeout(r, 100));
      const palOpen = document.querySelector('#modal-palette')?.hidden === false;
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
      await new Promise(r => setTimeout(r, 100));
      const palClosed = document.querySelector('#modal-palette')?.hidden === true;
      return {
        projectsVisible: document.querySelector('[data-panneau="lancer"]')?.hidden === false,
        palOpen,
        palClosed
      };
    })()`);
    ok(
      '6. Settings tab (reorganized categories, Notifications/Ask toggle + search), Projects tab, and Command Palette render and toggle cleanly',
      settingsRes.visible && settingsRes.inputs >= 10 && settingsCatsRes.totalCats >= 4 && settingsCatsRes.switched >= 4 && settingsCatsRes.searchOk && settingsCatsRes.notifCardVisible && settingsCatsRes.catHeadTitle.length > 0 && settingsCatsRes.notifSyncOk && modalsRes.projectsVisible && modalsRes.palOpen && modalsRes.palClosed,
      JSON.stringify({ settingsRes, settingsCatsRes, modalsRes })
    );

    // 6b. 4-Step Setup Guide opens visibly (opacity=1 even when unfocused), walks all 4 steps & shows Cloudflare + Tailscale guidance (FR/EN)
    const guideRes = await cdp.evalJson(`(async () => {
      document.querySelector('[data-onglet="reglages"]')?.click();
      await new Promise(r => setTimeout(r, 120));
      const envGrid = document.querySelector('#guide-env-grid');
      if (envGrid) {
        const s = document.createElement('span');
        s.id = 'qa-guide-env-sentinel';
        envGrid.appendChild(s);
      }
      document.querySelector('#btn-nav-guide')?.click();
      const modal = document.querySelector('#modal-guide');
      const opDeadline = Date.now() + 8000;
      let opacity = 0;
      while (Date.now() < opDeadline) {
        await new Promise(r => setTimeout(r, 40));
        opacity = modal ? Number(getComputedStyle(modal).opacity) : 0;
        const envReady = !document.querySelector('#qa-guide-env-sentinel');
        if (modal?.hidden === false && opacity >= 0.99 && envReady) break;
      }
      await new Promise(r => setTimeout(r, 40));
      const opened = modal?.hidden === false;
      document.querySelector('[data-guide-step="2"]')?.click();
      await new Promise(r => setTimeout(r, 120));
      // Cloudflare Quick Tunnel guidance panel
      document.querySelector('[data-guide-tunnel="cloudflare"]')?.click();
      await new Promise(r => setTimeout(r, 120));
      const cfVisible = document.querySelector('#guide-cf-opts')?.hidden === false;
      const tsHiddenWhenCf = document.querySelector('#guide-ts-opts')?.hidden === true;
      const cfStepsCount = [...document.querySelectorAll('#guide-cf-opts .guide-cf-steps li')].filter(li => li.textContent.trim().length > 10).length;
      const cfStatusText = (document.querySelector('#guide-cf-status')?.textContent || '').trim();
      const cfTitleBefore = (document.querySelector('#guide-cf-opts strong')?.textContent || '').trim();
      // Switch language inside guide (Step 1) and verify Cloudflare guide text translates
      document.querySelector('[data-guide-step="0"]')?.click();
      await new Promise(r => setTimeout(r, 100));
      const curLang = document.documentElement.lang === 'fr' ? 'fr' : 'en';
      const altLang = curLang === 'fr' ? 'en' : 'fr';
      document.querySelector('[data-guide-lang="' + altLang + '"]')?.click();
      await new Promise(r => setTimeout(r, 200));
      document.querySelector('[data-guide-step="2"]')?.click();
      await new Promise(r => setTimeout(r, 100));
      const cfTitleAfter = (document.querySelector('#guide-cf-opts strong')?.textContent || '').trim();
      // Restore initial language
      document.querySelector('[data-guide-step="0"]')?.click();
      await new Promise(r => setTimeout(r, 80));
      document.querySelector('[data-guide-lang="' + curLang + '"]')?.click();
      await new Promise(r => setTimeout(r, 160));
      document.querySelector('[data-guide-step="2"]')?.click();
      await new Promise(r => setTimeout(r, 100));
      // Switch to Tailscale Funnel -> Cloudflare hides, Tailscale shows
      document.querySelector('[data-guide-tunnel="funnel"]')?.click();
      await new Promise(r => setTimeout(r, 120));
      const tsVisible = document.querySelector('#guide-ts-opts')?.hidden === false;
      const cfHiddenWhenTs = document.querySelector('#guide-cf-opts')?.hidden === true;
      // Switch to Local only -> both hide
      document.querySelector('[data-guide-tunnel="none"]')?.click();
      await new Promise(r => setTimeout(r, 100));
      const bothHiddenWhenNone = document.querySelector('#guide-cf-opts')?.hidden === true && document.querySelector('#guide-ts-opts')?.hidden === true;
      document.querySelector('[data-guide-step="3"]')?.click();
      for (let i = 0; i < 20 && document.querySelector('[data-guide-page="3"]')?.hidden !== false; i++) await new Promise(r => setTimeout(r, 50));
      const step4Visible = document.querySelector('[data-guide-page="3"]')?.hidden === false;
      document.querySelector('#guide-fermer')?.click();
      await new Promise(r => setTimeout(r, 100));
      return {
        opened,
        opacity,
        cfVisible,
        tsHiddenWhenCf,
        cfStepsCount,
        cfStatusNonEmpty: cfStatusText.length > 0,
        cfTranslated: cfTitleBefore.length > 0 && cfTitleAfter.length > 0 && cfTitleBefore !== cfTitleAfter,
        tsVisible,
        cfHiddenWhenTs,
        bothHiddenWhenNone,
        step4Visible,
        closed: modal?.hidden === true,
      };
    })()`);
    ok(
      '6b. 4-Step Setup Guide renders Cloudflare + Tailscale guidance (FR/EN), toggles panels cleanly, and closes',
      guideRes.opened && guideRes.opacity >= 0.99 && guideRes.cfVisible && guideRes.tsHiddenWhenCf && guideRes.cfStepsCount === 4 && guideRes.cfStatusNonEmpty && guideRes.cfTranslated && guideRes.tsVisible && guideRes.cfHiddenWhenTs && guideRes.bothHiddenWhenNone && guideRes.step4Visible && guideRes.closed,
      JSON.stringify(guideRes)
    );

    // 6b2. Reduced motion: the system setting applies live (no reload) and no panel stays stuck at opacity 0
    const motionState = reduced => `(async () => {
      document.querySelector('[data-onglet="reglages"]')?.click();
      await new Promise(r => setTimeout(r, 80));
      document.querySelector('[data-onglet="studio"]')?.click();
      let opacity = 0;
      for (let i = 0; i < 60; i++) {
        await new Promise(r => setTimeout(r, 50));
        const panel = document.querySelector('.panneau:not([hidden])');
        opacity = panel ? Number(getComputedStyle(panel).opacity) : 0;
        if (opacity >= 0.99 && document.body.classList.contains('animations-reduites') === ${reduced}) break;
      }
      return { reduced: document.body.classList.contains('animations-reduites'), opacity };
    })()`;
    await cdp.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] });
    const motionOff = await cdp.evalJson(motionState(true));
    await cdp.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'no-preference' }] });
    const motionOn = await cdp.evalJson(motionState(false));
    ok(
      '6b2. System reduced-motion toggles live and panels stay visible',
      motionOff.reduced === true && motionOff.opacity >= 0.99 && motionOn.reduced === false && motionOn.opacity >= 0.99,
      JSON.stringify({ motionOff, motionOn })
    );

    // 6b3. Editor shows images, and the text of a source file above the 200 KiB event limit
    for (const dir of [projA, projB]) {
      fs.writeFileSync(path.join(dir, 'pic.png'), Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhWpXdQAAAABJRU5ErkJggg==', 'base64'));
      fs.writeFileSync(path.join(dir, 'big.rs'), 'fn big() {}\n'.repeat(20000));
    }
    const viewer = await cdp.evalJson(`(async () => {
      // Waits for the content itself: slow CI runners need more than a fixed delay.
      const open = async (chemin, pret) => {
        await afficherFichierEditeur({ chemin, existe: true, avant: null, apres: null, outil: 'read_file', etat: 'r' }, false);
        for (let i = 0; i < ${80 * PATIENCE} && !pret(); i++) await new Promise(r => setTimeout(r, 100));
      };
      document.querySelector('[data-onglet="studio"]')?.click();
      await open('pic.png', () => document.querySelector('#ed-code img')?.naturalWidth > 0);
      const imageWidth = document.querySelector('#ed-code img')?.naturalWidth || 0;
      await open('big.rs', () => document.querySelector('#ed-code').textContent.includes('big'));
      const text = document.querySelector('#ed-code').textContent;
      return { imageWidth, rustShown: text.includes('big'), start: text.slice(0, 120), shown: fichierAffiche?.chemin || '', empty: !document.querySelector('#ed-vide').hidden, edit: estModeIdeActif() };
    })()`);
    ok('6b3. Editor renders an image and a large Rust file', viewer.imageWidth > 0 && viewer.rustShown, JSON.stringify(viewer));

    // 6c. Changelog modal: technical details unchecked by default, tech block hidden, summaries present,
    // no internal decision IDs (D-0xxx) in non-technical view, pagination & < 100ms open/filter perf on 50 releases
    // 100 ms on a real computer, checked before every push; GitHub's shared machines are slower (a Mac took 160 ms).
    const budgetMs = process.env.CI ? 300 : 100;
    const changelogRes = await cdp.evalJson(`(async () => {
      localStorage.removeItem('changelog_tech');
      const releases = [];
      for (let i = 0; i < 50; i++) {
        const minor = 40 - Math.floor(i / 2);
        const patch = i % 2 === 0 ? 1 : 0;
        const ver = '3.' + minor + '.' + patch;
        releases.push({
          version: ver,
          tag: 'v' + ver,
          publishedAt: '2026-12-15T10:00:00Z',
          prerelease: false,
          url: 'https://github.com/aznan-triks/rebound-mcp/releases/tag/v' + ver,
          notes: i === 0
            ? '### Added\\n\\n**Plain** :\\n- **Web-tool safety guard (D-0006)**: switches side-effect tools to confirmation mode automatically.\\n- **Faster startup**: lighter dashboard rendering on low-spec hardware.\\n\\n**Technical** :\\n- \`rust/src/aistudio.rs\`: enforced D-0006 check_backend_mode_gate.\\n'
            : '### Changed\\n\\n**Plain** :\\n- **Release highlight ' + i + '**: smoother workflow and cleaner interface for version ' + ver + '.\\n\\n**Technical** :\\n- \`interface/app.js\`: internal refactor #' + i + ' (D-000' + ((i % 9) + 1) + ').\\n',
        });
      }
      const fakeUpd = {
        currentVersion: '3.37.0',
        latestVersion: releases[0].version,
        updateAvailable: true,
        releasesBehind: 6,
        releaseUrl: releases[0].url,
        releaseNotes: releases[0].notes,
        releases,
      };
      if (typeof window.majAffichageUpdate === 'function') window.majAffichageUpdate(fakeUpd);
      // A server refresh landing mid-test would replace the fake releases with the real ones.
      const majReelle = window.majAffichageUpdate;
      window.majAffichageUpdate = () => {};

      const updTechDefaultUnchecked = document.querySelector('#upd-notes-tech')?.checked === false;
      const modalTechDefaultUnchecked = document.querySelector('#changelog-tech')?.checked === false;

      // Best of three: one slow frame of a busy machine is not a slow window.
      let openMs = Infinity;
      for (let essai = 0; essai < 3 && openMs >= 100; essai++) {
        if (essai) window.fermerModalChangelog();
        const tOpen0 = performance.now();
        if (typeof window.ouvrirModalChangelog === 'function') window.ouvrirModalChangelog();
        await new Promise(r => requestAnimationFrame(() => r()));
        openMs = Math.min(openMs, Math.round((performance.now() - tOpen0) * 100) / 100);
      }

      const modal = document.querySelector('#modal-changelog');
      const body = document.querySelector('#changelog-body');
      const opened = modal?.hidden === false;
      const techStillUnchecked = document.querySelector('#changelog-tech')?.checked === false;
      const techBlocks = [...(body?.querySelectorAll('.cl-subblock-tech') || [])];
      const techReallyHidden = techBlocks.length > 0 && techBlocks.every(el => getComputedStyle(el).display === 'none');

      const perVersionSummaries = body?.querySelectorAll('.cl-summary').length || 0;
      const consolidatedSummary = !!body?.querySelector('.cl-consolidated-summary');
      const initialCards = body?.querySelectorAll('.cl-release').length || 0;
      const loadMoreBtn = body?.querySelector('.cl-load-more-btn');
      const hasLoadMore = !!loadMoreBtn;

      const visibleText = [...(body?.querySelectorAll('.cl-consolidated-summary, .cl-summary, .cl-subblock-plain') || [])]
        .filter(el => getComputedStyle(el).display !== 'none')
        .map(el => el.textContent || '')
        .join(' ');
      const hasDecisionIdInVisible = /D-0\\d{3}/i.test(visibleText);

      if (loadMoreBtn) loadMoreBtn.click();
      const cardsAfterMore = body?.querySelectorAll('.cl-release').length || 0;

      const searchEl = document.querySelector('#changelog-search');
      const tFilter0 = performance.now();
      if (searchEl) {
        searchEl.value = 'highlight 42';
        if (typeof window.majModalChangelog === 'function') window.majModalChangelog();
      }
      await new Promise(r => requestAnimationFrame(() => r()));
      const filterMs = Math.round((performance.now() - tFilter0) * 100) / 100;
      const filteredCards = body?.querySelectorAll('.cl-release').length || 0;

      if (searchEl) {
        searchEl.value = '';
        if (typeof window.majModalChangelog === 'function') window.majModalChangelog();
      }
      const cb = document.querySelector('#changelog-tech');
      if (cb) { cb.checked = true; cb.dispatchEvent(new Event('change', { bubbles: true })); }
      const techVisibleAfterToggle = [...(body?.querySelectorAll('.cl-subblock-tech') || [])]
        .some(el => getComputedStyle(el).display !== 'none');
      if (cb) { cb.checked = false; cb.dispatchEvent(new Event('change', { bubbles: true })); }
      localStorage.removeItem('changelog_tech');

      document.querySelector('#changelog-fermer')?.click();
      await new Promise(r => setTimeout(r, 60));
      window.majAffichageUpdate = majReelle;
      return {
        updTechDefaultUnchecked,
        modalTechDefaultUnchecked,
        opened,
        techStillUnchecked,
        techReallyHidden,
        perVersionSummaries,
        consolidatedSummary,
        initialCards,
        hasLoadMore,
        cardsAfterMore,
        hasDecisionIdInVisible,
        openMs,
        filterMs,
        filteredCards,
        techVisibleAfterToggle,
        closed: modal?.hidden === true,
      };
    })()`);
    ok(
      '6c. Changelog modal: tech unchecked by default, hidden tech block, summaries, zero D-0xxx leak, pagination & <100ms perf',
      changelogRes.updTechDefaultUnchecked &&
        changelogRes.modalTechDefaultUnchecked &&
        changelogRes.opened &&
        changelogRes.techStillUnchecked &&
        changelogRes.techReallyHidden &&
        changelogRes.perVersionSummaries >= 8 &&
        changelogRes.consolidatedSummary &&
        changelogRes.initialCards <= 10 &&
        changelogRes.hasLoadMore &&
        changelogRes.cardsAfterMore > changelogRes.initialCards &&
        !changelogRes.hasDecisionIdInVisible &&
        changelogRes.openMs < budgetMs &&
        changelogRes.filterMs < budgetMs &&
        changelogRes.filteredCards === 1 &&
        changelogRes.techVisibleAfterToggle &&
        changelogRes.closed,
      JSON.stringify(changelogRes)
    );

    // 6d. Command Palette (Ctrl+K) executes real commands with concrete effects + data-action="restaurer" reverts settings
    const cmdAuditRes = await cdp.evalJson(`(async () => {
      const wait = ms => new Promise(r => setTimeout(r, ms));
      const runPaletteByQuery = async q => {
        window.ouvrirPalette('cmd');
        await wait(120);
        const inp = document.querySelector('#palette-input');
        inp.value = q;
        inp.dispatchEvent(new Event('input', { bubbles: true }));
        await wait(120);
        const first = document.querySelector('#palette-list .palette-item');
        if (!first) return false;
        first.click();
        await wait(220);
        return true;
      };

      // Palette count check
      window.ouvrirPalette('cmd');
      await wait(120);
      const totalItems = document.querySelectorAll('#palette-list .palette-item').length;
      window.fermerPalette();
      await wait(80);

      // 1) Execute Doctor command from palette -> #modal-doctor opens
      const docRan = await runPaletteByQuery('Doctor');
      const docOpened = document.querySelector('#modal-doctor')?.hidden === false;
      document.querySelector('#doctor-fermer')?.click();
      await wait(100);

      // 2) Execute Guide command from palette -> #modal-guide opens
      const guideRan = await runPaletteByQuery('Guide');
      const guideOpened = document.querySelector('#modal-guide')?.hidden === false;
      document.querySelector('#guide-fermer')?.click();
      await wait(100);

      // 3) Execute Integrate tab command from palette -> integrer panel visible
      const intRan = await runPaletteByQuery('Integr');
      const intOpened = document.querySelector('[data-panneau="integrer"]')?.hidden === false;

      // 4) Execute data-action="restaurer" in Settings -> actually reverts modified setting
      document.querySelector('[data-onglet="reglages"]')?.click();
      await wait(160);
      const tunSel = document.querySelector('#c-easy_tunnel');
      const initialTun = tunSel ? tunSel.value : '';
      const targetTun = initialTun === 'none' ? 'cloudflare' : 'none';
      if (tunSel) {
        tunSel.value = targetTun;
        tunSel.dispatchEvent(new Event('change', { bubbles: true }));
      }
      await wait(450);
      const afterEditTun = document.querySelector('#c-easy_tunnel')?.value || '';
      document.querySelector('#btn-restaurer-global')?.click();
      await wait(150);
      const confirmShown = document.querySelector('#bandeau-confirm')?.hidden === false;
      document.querySelector('#btn-confirm-ok')?.click();
      for (let i = 0; i < 40 && (document.querySelector('#c-easy_tunnel')?.value || '') !== initialTun; i++) await wait(100);
      const afterRestoreTun = document.querySelector('#c-easy_tunnel')?.value || '';

      return {
        totalItems,
        docRan,
        docOpened,
        guideRan,
        guideOpened,
        intRan,
        intOpened,
        initialTun,
        afterEditTun,
        confirmShown,
        afterRestoreTun,
        restoredOk: initialTun.length > 0 && afterEditTun === targetTun && afterRestoreTun === initialTun,
      };
    })()`);
    ok(
      '6d. Command Palette (Ctrl+K) executes real commands (Doctor, Guide, Integrate) & data-action="restaurer" reverts settings',
      cmdAuditRes.totalItems >= 5 && cmdAuditRes.docRan && cmdAuditRes.docOpened && cmdAuditRes.guideRan && cmdAuditRes.guideOpened && cmdAuditRes.intRan && cmdAuditRes.intOpened && cmdAuditRes.confirmShown && cmdAuditRes.restoredOk,
      JSON.stringify(cmdAuditRes)
    );

    // 6c. Universal responsive multi-viewport QA: zero horizontal overflow, anchored buttons, centered/contained SVG icons & tooltips
    const viewports = [
      { name: 'small', width: 760, height: 620 },
      { name: 'square', width: 860, height: 860 },
      { name: 'portrait', width: 640, height: 960 },
      { name: 'standard', width: 1280, height: 800 },
      { name: 'large', width: 1920, height: 1080 },
      { name: 'ultrawide', width: 2560, height: 1080 },
    ];
    const vpReport = [];
    // Headless windows lack system focus on CI runners, so focus() would fire no focusin (tooltips).
    await cdp.send('Emulation.setFocusEmulationEnabled', { enabled: true });
    await cdp.evalJson(`(() => { document.querySelector('[data-onglet="studio"]')?.click(); return true; })()`);
    await sleep(150);
    for (const vp of viewports) {
      await cdp.send('Emulation.setDeviceMetricsOverride', {
        width: vp.width,
        height: vp.height,
        deviceScaleFactor: 1,
        mobile: false,
      });
      await sleep(160);
      const check = await cdp.evalJson(`(async () => {
        const wait = ms => new Promise(r => setTimeout(r, ms));
        const ids = ['#studio-vue-solo', '#studio-vue-multi', '#studio-seance-btn', '#studio-menu-btn'];
        const snap = () => Object.fromEntries(ids.map(sel => {
          const el = document.querySelector(sel);
          const r = el ? el.getBoundingClientRect() : null;
          return [sel, r ? { x: r.x, y: r.y, right: r.right, w: r.width, h: r.height } : null];
        }));
        // Measured once the bar has settled: the same places six frames in a row.
        const settled = async () => {
          let last = '', same = 0;
          for (let i = 0; i < 240 && same < 6; i++) {
            await new Promise(r => requestAnimationFrame(() => r()));
            const now = JSON.stringify(snap());
            same = now === last ? same + 1 : 0;
            last = now;
          }
          return snap();
        };
        document.querySelector('#studio-vue-solo')?.click();
        await wait(140);
        const soloRects = await settled();
        const soloOverflow = document.documentElement.scrollWidth - window.innerWidth;
        const offscreenSolo = ids.filter(sel => !soloRects[sel] || soloRects[sel].x < -1 || soloRects[sel].right > window.innerWidth + 1);

        const badIcons = [];
        for (const svg of document.querySelectorAll('button .ui-ico, a.mini-btn .ui-ico')) {
          const btn = svg.closest('button, a');
          if (!btn) continue;
          const br = btn.getBoundingClientRect();
          const sr = svg.getBoundingClientRect();
          if (br.width <= 0 || br.height <= 0 || sr.width <= 0 || sr.height <= 0) continue;
          const overflows = sr.left < br.left - 1.5 || sr.right > br.right + 1.5 || sr.top < br.top - 1.5 || sr.bottom > br.bottom + 1.5;
          let offCenter = false;
          if (btn.classList.contains('mini-ico')) {
            const dx = Math.abs((sr.left + sr.width / 2) - (br.left + br.width / 2));
            const dy = Math.abs((sr.top + sr.height / 2) - (br.top + br.height / 2));
            offCenter = dx > 1.5 || dy > 1.5;
          }
          if (overflows || offCenter) {
            badIcons.push({ id: btn.id || btn.className, overflows, offCenter });
          }
        }

        document.querySelector('#studio-vue-multi')?.click();
        await wait(160);
        const multiRects = await settled();
        const multiOverflow = document.documentElement.scrollWidth - window.innerWidth;
        const anchorShift = ids.filter(sel => {
          const a = soloRects[sel], b = multiRects[sel];
          return !a || !b || Math.abs(a.x - b.x) > 1 || Math.abs(a.y - b.y) > 1;
        });

        const tipBtn = document.querySelector('#studio-seance-btn');
        tipBtn?.focus();
        await wait(60);
        const tipEl = document.querySelector('#ui-tooltip');
        const tipRect = tipEl && !tipEl.hidden ? tipEl.getBoundingClientRect() : null;
        const tipOk = !!(tipEl && !tipEl.hidden && tipEl.textContent.trim().length > 3 && tipRect && tipRect.left >= 0 && tipRect.right <= window.innerWidth + 1);
        tipBtn?.blur();

        document.querySelector('#studio-vue-solo')?.click();
        await wait(100);
        return {
          soloOverflow,
          multiOverflow,
          offscreenSolo,
          anchorShift,
          badIcons: badIcons.slice(0, 5),
          tipOk,
        };
      })()`);
      vpReport.push({ ...vp, ...check });
    }
    await cdp.send('Emulation.setFocusEmulationEnabled', { enabled: false });
    await cdp.send('Emulation.clearDeviceMetricsOverride');
    ok(
      '6c. Universal responsive multi-viewport (small/square/portrait/standard/large/ultrawide): zero overflow, anchored Solo<->Multi, centered/contained SVG icons & tooltips',
      vpReport.every(v => v.soloOverflow <= 1 && v.multiOverflow <= 1 && v.offscreenSolo.length === 0 && v.anchorShift.length === 0 && v.badIcons.length === 0 && v.tipOk),
      JSON.stringify(vpReport)
    );

    // 6c2. Topbar un-compacts cleanly after wide -> narrow -> wide resize (tab labels restored, compact-tabs cleared)
    await cdp.send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
    await sleep(180);
    await cdp.send('Emulation.setDeviceMetricsOverride', { width: 520, height: 800, deviceScaleFactor: 1, mobile: false });
    await sleep(220);
    const narrowCompact = await cdp.evalJson(`(() => {
      if (typeof window.ajusterModeInstancesBarre === 'function') window.ajusterModeInstancesBarre();
      const b = document.querySelector('.barre');
      return { hasCompactTabs: Boolean(b && b.classList.contains('compact-tabs')), width: b ? b.clientWidth : 0 };
    })()`);
    await cdp.send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
    await sleep(220);
    const wideRestored = await cdp.evalJson(`(() => {
      if (typeof window.ajusterModeInstancesBarre === 'function') window.ajusterModeInstancesBarre();
      const b = document.querySelector('.barre');
      const lbl = document.querySelector('.onglets button > span[data-t]');
      const lblDisplay = lbl ? getComputedStyle(lbl).display : 'none';
      return {
        hasCompactTabs: Boolean(b && b.classList.contains('compact-tabs')),
        hasCompactTitre: Boolean(b && b.classList.contains('compact-titre')),
        lblDisplay,
        width: b ? b.clientWidth : 0,
      };
    })()`);
    await cdp.send('Emulation.clearDeviceMetricsOverride');
    ok(
      '6c2. Topbar un-compacts cleanly after wide -> narrow -> wide resize (compact-tabs cleared & tab labels visible)',
      narrowCompact.hasCompactTabs && !wideRestored.hasCompactTabs && wideRestored.lblDisplay !== 'none',
      JSON.stringify({ narrowCompact, wideRestored })
    );

    // 6f. Projects page (Vague 2B): view modes (comfort/compact/list), adaptive columns, all sort modes,
    // favorite pinning, manual reorder (move buttons + drag & drop), display rules, and persistence across reload.
    const projCJson = JSON.stringify(projC);
    const projLayoutSetup = await cdp.evalJson(`(async () => {
      const wait = ms => new Promise(r => setTimeout(r, ms));
      document.querySelector('[data-onglet="lancer"]')?.click();
      await wait(150);
      const addDrawer = document.querySelector('#carte-ajout-projet');
      if (addDrawer?.hidden) {
        document.querySelector('#btn-toggle-ajout-projet')?.click();
        await wait(80);
      }
      const inp = document.querySelector('#perm-dos');
      if (inp) {
        inp.value = ${projCJson};
        inp.dispatchEvent(new Event('input', { bubbles: true }));
        inp.dispatchEvent(new Event('change', { bubbles: true }));
      }
      document.querySelector('#btn-ajouter-perm')?.click();
      return true;
    })()`);
    await waitFor(async () => {
      const cnt = await cdp.evalJson(`document.querySelectorAll('#liste-permanentes .perm-card').length`);
      return cnt >= 3 ? cnt : null;
    }, 10000, 150);

    const proj2bRes = await cdp.evalJson(`(async () => {
      const wait = ms => new Promise(r => setTimeout(r, ms));
      const getNames = () => [...document.querySelectorAll('#liste-permanentes .perm-card .perm-card-nom')].map(el => el.textContent.trim());
      const getKeys = () => [...document.querySelectorAll('#liste-permanentes .perm-card')].map(el => el.dataset.projKey);
      const list = document.querySelector('#liste-permanentes');
      const triSel = document.querySelector('#tri-projets');
      const colsSel = document.querySelector('#cols-projets');

      // 1) View switcher: confort -> compact -> liste + columns selector
      document.querySelector('#vue-projets [data-proj-vue="compact"]')?.click();
      await wait(80);
      const compactOk = list?.dataset.projVue === 'compact' && colsSel?.hidden === false;
      if (colsSel) {
        colsSel.value = '3';
        colsSel.dispatchEvent(new Event('change', { bubbles: true }));
      }
      await wait(80);
      const cols3Ok = list?.dataset.projCols === '3';
      document.querySelector('#vue-projets [data-proj-vue="liste"]')?.click();
      await wait(80);
      const firstCardDir = document.querySelector('#liste-permanentes .perm-card')
        ? getComputedStyle(document.querySelector('#liste-permanentes .perm-card')).flexDirection
        : '';
      const listOk = list?.dataset.projVue === 'liste' && colsSel?.hidden === true && firstCardDir === 'row';
      document.querySelector('#vue-projets [data-proj-vue="confort"]')?.click();
      await wait(80);
      const confortOk = list?.dataset.projVue === 'confort';

      // 2) Test all sort modes on real projects (alpha active, beta active, gamma stopped)
      const sortResults = {};
      for (const mode of ['nom-asc', 'nom-desc', 'actif', 'port', 'ajout', 'recent', 'alertes', 'manuel']) {
        triSel.value = mode;
        triSel.dispatchEvent(new Event('change', { bubbles: true }));
        await wait(60);
        sortResults[mode] = getNames();
      }
      const sortAscOk = JSON.stringify(sortResults['nom-asc']) === JSON.stringify(['proj-alpha', 'proj-beta', 'proj-gamma']);
      const sortDescOk = JSON.stringify(sortResults['nom-desc']) === JSON.stringify(['proj-gamma', 'proj-beta', 'proj-alpha']);
      const sortActifOk = sortResults['actif'][2] === 'proj-gamma';
      const sortAllValid = Object.values(sortResults).every(arr => arr.length === 3);

      // 3) Favorite pinning keeps pinned project first (even under nom-asc)
      triSel.value = 'nom-asc';
      triSel.dispatchEvent(new Event('change', { bubbles: true }));
      await wait(60);
      const gammaCard = [...document.querySelectorAll('#liste-permanentes .perm-card')]
        .find(c => c.querySelector('.perm-card-nom')?.textContent.trim() === 'proj-gamma');
      gammaCard?.querySelector('.perm-pin-btn')?.click();
      await wait(80);
      const pinnedFirstOk = getNames()[0] === 'proj-gamma';
      // Unpin gamma so manual reorder tests are clean
      document.querySelector('#liste-permanentes .perm-card .perm-pin-btn')?.click();
      await wait(80);
      const unpinnedOk = getNames()[0] === 'proj-alpha';

      // 4) Manual reorder via accessible Move Up button + HTML5 Drag & Drop
      const beforeMove = getNames();
      const cardsBefore = [...document.querySelectorAll('#liste-permanentes .perm-card')];
      cardsBefore[1]?.querySelector('[data-proj-move="up"]')?.click();
      await wait(80);
      const afterMoveBtn = getNames();
      const moveBtnOk = afterMoveBtn[0] === beforeMove[1] && afterMoveBtn[1] === beforeMove[0] && triSel.value === 'manuel';

      // Drag card[2] onto card[0] (before half -> becomes index 0)
      const cardsDrag = [...document.querySelectorAll('#liste-permanentes .perm-card')];
      const srcCard = cardsDrag[2];
      const dstCard = cardsDrag[0];
      const dstRect = dstCard.getBoundingClientRect();
      const dt = new DataTransfer();
      srcCard.dispatchEvent(new DragEvent('dragstart', { bubbles: true, cancelable: true, dataTransfer: dt }));
      dstCard.dispatchEvent(new DragEvent('dragover', { bubbles: true, cancelable: true, dataTransfer: dt, clientX: dstRect.left + 2, clientY: dstRect.top + 2 }));
      dstCard.dispatchEvent(new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer: dt, clientX: dstRect.left + 2, clientY: dstRect.top + 2 }));
      srcCard.dispatchEvent(new DragEvent('dragend', { bubbles: true, cancelable: true, dataTransfer: dt }));
      await wait(80);
      const afterDragNames = getNames();
      const afterDragKeys = getKeys();
      const dragOk = afterDragNames[0] === afterMoveBtn[2];

      // 5) Display rules popover: showPath, showUrl, showMetrics, groupByState, hideStopped
      document.querySelector('#btn-proj-regles')?.click();
      await wait(80);
      const popOpen = document.querySelector('#proj-regles-pop')?.hidden === false;

      const setRule = async (id, val) => {
        const el = document.querySelector(id);
        if (el && el.checked !== val) {
          el.checked = val;
          el.dispatchEvent(new Event('change', { bubbles: true }));
          await wait(60);
        }
      };
      await setRule('#rule-proj-path', false);
      const pathHiddenOk = document.querySelectorAll('#liste-permanentes .instance-card-path').length === 0;
      await setRule('#rule-proj-url', false);
      const urlHiddenOk = document.querySelectorAll('#liste-permanentes .perm-link-preview').length === 0;
      await setRule('#rule-proj-metrics', false);
      const metricsHiddenOk = document.querySelectorAll('#liste-permanentes .perm-metrics-badge').length === 0;
      await setRule('#rule-proj-group', true);
      const groupsOk = document.querySelectorAll('#liste-permanentes .perm-group-header').length === 2;
      await setRule('#rule-proj-hide-stopped', true);
      const hideStoppedOk = getNames().length === 2 && !getNames().includes('proj-gamma');

      // Leave compact + 2 cols + hideStopped=false + groupByState=true + showPath=false to verify persistence after reload
      await setRule('#rule-proj-hide-stopped', false);
      document.querySelector('#vue-projets [data-proj-vue="compact"]')?.click();
      await wait(60);
      if (colsSel) {
        colsSel.value = '2';
        colsSel.dispatchEvent(new Event('change', { bubbles: true }));
      }
      await wait(80);
      const expectedAfterReload = getNames();
      return {
        compactOk, cols3Ok, listOk, confortOk,
        sortAscOk, sortDescOk, sortActifOk, sortAllValid,
        pinnedFirstOk, unpinnedOk,
        moveBtnOk, dragOk,
        popOpen, pathHiddenOk, urlHiddenOk, metricsHiddenOk, groupsOk, hideStoppedOk,
        expectedAfterReload, afterDragKeys
      };
    })()`);

    // Reload page to verify persistence of view, columns, manual order, and display rules
    await cdp.send('Page.reload', { ignoreCache: false });
    await waitFor(async () => {
      const okReady = await cdp.evalJson(`document.querySelectorAll('#liste-permanentes .perm-card').length >= 3`);
      return okReady || null;
    }, 15000, 150);

    const projReloadRes = await cdp.evalJson(`(async () => {
      const wait = ms => new Promise(r => setTimeout(r, ms));
      document.querySelector('[data-onglet="lancer"]')?.click();
      // Wait for the real post-reload state (cards + persisted group headers) instead of a fixed delay:
      // the list is re-rendered asynchronously after the tab switch and was read empty under load.
      for (let i = 0; i < 100; i++) {
        if (document.querySelectorAll('#liste-permanentes .perm-card').length >= 3 &&
            document.querySelectorAll('#liste-permanentes .perm-group-header').length >= 2) break;
        await wait(50);
      }
      const list = document.querySelector('#liste-permanentes');
      const names = [...document.querySelectorAll('#liste-permanentes .perm-card .perm-card-nom')].map(el => el.textContent.trim());
      const tri = document.querySelector('#tri-projets')?.value;
      const vue = list?.dataset.projVue;
      const cols = list?.dataset.projCols;
      const pathCount = document.querySelectorAll('#liste-permanentes .instance-card-path').length;
      const groupCount = document.querySelectorAll('#liste-permanentes .perm-group-header').length;
      // Reset rules & manual order cleanly (anti-misclick confirmations enabled by default)
      document.querySelector('#btn-proj-regles')?.click();
      await wait(60);
      document.querySelector('#btn-proj-rules-reset')?.click();
      await wait(80);
      const rulesConfirmShown = document.querySelector('#bandeau-confirm')?.hidden === false;
      document.querySelector('#btn-confirm-ok')?.click();
      await wait(60);
      document.querySelector('#btn-proj-order-reset')?.click();
      await wait(80);
      const orderConfirmShown = document.querySelector('#bandeau-confirm')?.hidden === false;
      document.querySelector('#btn-confirm-ok')?.click();
      await wait(60);
      // Opt-out check: disabling confirmDestructive runs reset directly without banner, then re-enable it
      const cdCb = document.querySelector('#set-confirm-destructive');
      let bypassWorked = false;
      if (cdCb) {
        cdCb.checked = false;
        cdCb.dispatchEvent(new Event('change', { bubbles: true }));
        await wait(60);
        document.querySelector('#btn-proj-rules-reset')?.click();
        await wait(60);
        bypassWorked = document.querySelector('#bandeau-confirm')?.hidden === true;
        cdCb.checked = true;
        cdCb.dispatchEvent(new Event('change', { bubbles: true }));
        await wait(60);
      }
      const resetPathCount = document.querySelectorAll('#liste-permanentes .instance-card-path').length;
      return { names, tri, vue, cols, pathCount, groupCount, resetPathCount, rulesConfirmShown, orderConfirmShown, bypassWorked };
    })()`);

    const reloadPersistedOk =
      projReloadRes.vue === 'compact' &&
      projReloadRes.cols === '2' &&
      projReloadRes.tri === 'manuel' &&
      projReloadRes.pathCount === 0 &&
      projReloadRes.groupCount === 2 &&
      projReloadRes.resetPathCount >= 3 &&
      projReloadRes.rulesConfirmShown &&
      projReloadRes.orderConfirmShown &&
      projReloadRes.bypassWorked &&
      JSON.stringify(projReloadRes.names) === JSON.stringify(proj2bRes.expectedAfterReload);

    ok(
      '6c. Projects page (views, adaptive cols, 8 sort modes, favorite pinning, drag&drop/buttons reorder + reload persistence, display rules)',
      projLayoutSetup &&
        proj2bRes.compactOk && proj2bRes.cols3Ok && proj2bRes.listOk && proj2bRes.confortOk &&
        proj2bRes.sortAscOk && proj2bRes.sortDescOk && proj2bRes.sortActifOk && proj2bRes.sortAllValid &&
        proj2bRes.pinnedFirstOk && proj2bRes.unpinnedOk &&
        proj2bRes.moveBtnOk && proj2bRes.dragOk &&
        proj2bRes.popOpen && proj2bRes.pathHiddenOk && proj2bRes.urlHiddenOk && proj2bRes.metricsHiddenOk && proj2bRes.groupsOk && proj2bRes.hideStoppedOk &&
        reloadPersistedOk,
      JSON.stringify({ proj2bRes, projReloadRes })
    );

    // 6d. Studio Bottom Bar: auto-replay step-by-step from step 1, direct #filmer in bottom bar, and revamped Plan pill/popover
    await cdp.evalJson(`(async () => {
      document.querySelector('[data-onglet="studio"]')?.click();
      await new Promise(r => setTimeout(r, 150));
      if (document.querySelector('#zone-studio')?.classList.contains('vue-multi')) {
        document.querySelector('#studio-vue-solo')?.click();
        await new Promise(r => setTimeout(r, 150));
      }
      const speedSel = document.querySelector('#studio-vitesse');
      if (speedSel) {
        speedSel.value = '0';
        speedSel.dispatchEvent(new Event('change', { bubbles: true }));
      }
      return true;
    })()`);

    await callMcpTool(mcpA.port, mcpA.token, 'write_file', { path: 'replay_step_1.js', content: 'export const step = 1;\n' });
    await sleep(220);
    await callMcpTool(mcpA.port, mcpA.token, 'write_file', { path: 'replay_step_2.js', content: 'export const step = 2;\n' });
    await sleep(220);
    await callMcpTool(mcpA.port, mcpA.token, 'write_file', { path: 'replay_step_3.js', content: 'export const step = 3;\n' });
    await sleep(220);

    await waitFor(async () => {
      const ready = await cdp.evalJson(`(() => {
        const rng = document.querySelector('#tl-range');
        const max = Number(rng?.max || 0);
        const has3 = typeof historiqueScene !== 'undefined' && historiqueScene.some(s => String(s.chemin || s.label || '').includes('replay_step_3.js'));
        return max >= 2 && has3 ? { max, len: historiqueScene.length } : null;
      })()`);
      return ready;
    }, 15000, 150);

    // Verify #filmer is directly visible in #studio-timeline without opening #studio-menu-pop
    const filmerBarCheck = await cdp.evalJson(`(() => {
      const btn = document.querySelector('#filmer');
      const menuPop = document.querySelector('#studio-menu-pop');
      const rect = btn ? btn.getBoundingClientRect() : null;
      return {
        exists: Boolean(btn),
        inTimeline: Boolean(btn && btn.closest('#studio-timeline')),
        notInDisplayMenu: Boolean(btn && !btn.closest('#studio-menu-pop')),
        menuClosed: Boolean(menuPop && menuPop.hidden),
        visible: Boolean(btn && !btn.hidden && rect && rect.width > 10 && rect.height > 10),
        hasTooltip: Boolean(btn && (btn.dataset.tooltip || btn.getAttribute('title'))),
      };
    })()`);

    // Position scrubber at step 1 (index 0), start auto-replay at 4x, and observe every step advance until the end
    const replayRes = await cdp.evalJson(`(async () => {
      const wait = ms => new Promise(r => setTimeout(r, ms));
      const rng = document.querySelector('#tl-range');
      const playBtn = document.querySelector('#tl-play');
      const speedSel = document.querySelector('#tl-speed');
      const bar = document.querySelector('#studio-timeline');
      const liveBtn = document.querySelector('#tl-live');
      const total = Number(rng.max) + 1;

      // Scrub to step 1 (index 0)
      rng.value = '0';
      rng.dispatchEvent(new Event('input', { bubbles: true }));
      await wait(60);
      const atStep1 = {
        val: Number(rng.value),
        mode: bar.dataset.mode,
        livePressed: liveBtn.getAttribute('aria-pressed'),
        file: document.querySelector('#ed-titre')?.textContent.trim() || '',
        info: document.querySelector('#tl-info')?.textContent.trim() || '',
      };

      // Set 4x speed and start auto-replay
      speedSel.value = '4';
      speedSel.dispatchEvent(new Event('change', { bubbles: true }));
      playBtn.click();
      await wait(40);
      const startedPlaying = {
        pressed: playBtn.getAttribute('aria-pressed'),
        label: playBtn.textContent.trim(),
        mode: bar.dataset.mode,
      };

      const seenSteps = [{ idx: Number(rng.value), file: document.querySelector('#ed-titre')?.textContent.trim() || '' }];
      let sawAnimDuringReplay = false;
      const animObs = new MutationObserver(() => {
        if (
          document.querySelector('#ed-code.en-frappe') ||
          document.querySelector('#ed-code .curseur') ||
          document.querySelector('#ed-code .ligne-ecrite') ||
          document.querySelector('#ed-code .efface') ||
          document.querySelector('#ed-code .ligne-scan-lu')
        ) {
          sawAnimDuringReplay = true;
        }
      });
      const edCodeEl = document.querySelector('#ed-code');
      if (edCodeEl) animObs.observe(edCodeEl, { attributes: true, childList: true, subtree: true });
      const deadline = Date.now() + 10000;
      while (Date.now() < deadline) {
        await wait(45);
        const cur = Number(rng.value);
        const file = document.querySelector('#ed-titre')?.textContent.trim() || '';
        if (seenSteps[seenSteps.length - 1].idx !== cur) {
          seenSteps.push({ idx: cur, file });
        }
        if (cur >= total - 1 && playBtn.getAttribute('aria-pressed') === 'false') break;
      }
      animObs.disconnect();

      const atEnd = {
        val: Number(rng.value),
        max: Number(rng.max),
        mode: bar.dataset.mode,
        playPressed: playBtn.getAttribute('aria-pressed'),
        livePressed: liveBtn.getAttribute('aria-pressed'),
        file: document.querySelector('#ed-titre')?.textContent.trim() || '',
      };
      const distinctFiles = [...new Set(seenSteps.map(s => s.file).filter(Boolean))];
      return { total, atStep1, startedPlaying, seenSteps, distinctFiles, sawAnimDuringReplay, atEnd };
    })()`);

    // Auto-replay from a middle step (step 2): must start there, never go back to step 1, and stop on live
    const replayMidRes = await cdp.evalJson(`(async () => {
      const wait = ms => new Promise(r => setTimeout(r, ms));
      const rng = document.querySelector('#tl-range');
      const playBtn = document.querySelector('#tl-play');
      const bar = document.querySelector('#studio-timeline');
      rng.value = '1';
      rng.dispatchEvent(new Event('input', { bubbles: true }));
      await wait(60);
      const startIdx = Number(rng.value);
      const startMode = bar.dataset.mode;
      playBtn.click();
      const seen = [Number(rng.value)];
      const deadline = Date.now() + 8000;
      while (Date.now() < deadline) {
        await wait(50);
        const cur = Number(rng.value);
        if (seen[seen.length - 1] !== cur) seen.push(cur);
        if (playBtn.getAttribute('aria-pressed') === 'false') break;
      }
      return { startIdx, startMode, seen, max: Number(rng.max), endMode: bar.dataset.mode };
    })()`);

    // Verify Plan system: rich active plan via real MCP plan_manage vs detail-less plan (static/non-clickable)
    await callMcpTool(mcpA.port, mcpA.token, 'plan_manage', {
      action: 'set',
      goal: 'Verify Studio Vague 3A controls',
      steps: [
        { id: 's1', title: 'Write replay_step_1.js', status: 'done', note: 'Completed first edit' },
        { id: 's2', title: 'Verify replay_step_2.js', status: 'in_progress', note: 'Active verification step' },
        { id: 's3', title: 'Finalize replay_step_3.js', status: 'pending' },
      ],
    });

    await waitFor(async () => {
      const okPlan = await cdp.evalJson(`(() => {
        const wrap = document.querySelector('#live-plan-wrap');
        const pill = document.querySelector('#live-plan-pill');
        return wrap && !wrap.hidden && pill && !pill.disabled && (pill.textContent || '').includes('1/3');
      })()`);
      return okPlan || null;
    }, 15000, 150);

    const planRes = await cdp.evalJson(`(async () => {
      const wait = ms => new Promise(r => setTimeout(r, ms));
      const pill = document.querySelector('#live-plan-pill');
      const pop = document.querySelector('#live-plan-pop');
      pill.click();
      await wait(80);
      const popRect = pop.getBoundingClientRect();
      const openOk = !pop.hidden && pill.getAttribute('aria-expanded') === 'true' && popRect.width > 180 && popRect.height > 80 && popRect.top >= 0 && popRect.bottom <= window.innerHeight + 2;
      const allCount = pop.querySelectorAll('.plan-step-row').length;

      // Filter to Remaining (should show 2 steps: in_progress + pending)
      pop.querySelector('[data-plan-filter="remaining"]')?.click();
      await wait(40);
      const remCount = pop.querySelectorAll('.plan-step-row').length;

      // Filter to Done (should show 1 step)
      pop.querySelector('[data-plan-filter="done"]')?.click();
      await wait(40);
      const doneCount = pop.querySelectorAll('.plan-step-row').length;

      // Back to All & verify Copy + Focus active + file link buttons exist
      pop.querySelector('[data-plan-filter="all"]')?.click();
      await wait(40);
      const hasFocusBtn = Boolean(pop.querySelector('#plan-focus-active'));
      const hasCopyBtn = Boolean(pop.querySelector('#plan-copy-md'));
      const hasFileLink = Boolean(pop.querySelector('.plan-step-link'));

      // Now simulate a summary-only plan with NO goals/steps: pill must be static & non-clickable
      majPlanStudio({ hasPlan: true, totalSteps: 2, doneSteps: 1, goals: [], steps: [] });
      await wait(40);
      const staticDisabled = pill.disabled === true;
      const staticClass = pill.classList.contains('statique');
      const staticCursor = getComputedStyle(pill).cursor === 'default';
      pill.click();
      await wait(40);
      const staticStaysClosed = pop.hidden === true && pill.getAttribute('aria-expanded') === 'false';

      // Clean up
      majPlanStudio(null);
      return { openOk, allCount, remCount, doneCount, hasFocusBtn, hasCopyBtn, hasFileLink, staticDisabled, staticClass, staticCursor, staticStaysClosed };
    })()`);

    const replayOk =
      replayRes.total >= 3 &&
      replayRes.atStep1.val === 0 &&
      replayRes.atStep1.mode === 'replay' &&
      replayRes.atStep1.livePressed === 'false' &&
      replayRes.startedPlaying.pressed === 'true' &&
      replayRes.startedPlaying.label === '⏸' &&
      replayRes.startedPlaying.mode === 'playing' &&
      replayRes.seenSteps.length >= 3 &&
      replayRes.seenSteps[0].idx === 0 &&
      replayRes.seenSteps[replayRes.seenSteps.length - 1].idx === replayRes.atEnd.max &&
      replayRes.distinctFiles.length >= 3 &&
      replayRes.sawAnimDuringReplay &&
      replayRes.atEnd.val === replayRes.atEnd.max &&
      replayRes.atEnd.mode === 'live' &&
      replayRes.atEnd.playPressed === 'false' &&
      replayRes.atEnd.livePressed === 'true' &&
      replayMidRes.startIdx === 1 &&
      replayMidRes.startMode === 'replay' &&
      replayMidRes.seen[0] === 1 &&
      !replayMidRes.seen.includes(0) &&
      replayMidRes.seen[replayMidRes.seen.length - 1] === replayMidRes.max &&
      replayMidRes.endMode === 'live';

    const filmerOk =
      filmerBarCheck.exists &&
      filmerBarCheck.inTimeline &&
      filmerBarCheck.notInDisplayMenu &&
      filmerBarCheck.menuClosed &&
      filmerBarCheck.visible &&
      filmerBarCheck.hasTooltip;

    const planOk =
      planRes.openOk &&
      planRes.allCount === 3 &&
      planRes.remCount === 2 &&
      planRes.doneCount === 1 &&
      planRes.hasFocusBtn &&
      planRes.hasCopyBtn &&
      planRes.hasFileLink &&
      planRes.staticDisabled &&
      planRes.staticClass &&
      planRes.staticCursor &&
      planRes.staticStaysClosed;

    ok(
      '6d. Studio bottom bar (auto-replay step-by-step from step 1, direct #filmer button, revamped Plan popover & non-clickable empty state)',
      replayOk && filmerOk && planOk,
      JSON.stringify({ filmerBarCheck, replayRes, replayMidRes, planRes })
    );

    // 6d2. Timeline: a step shows its own content, the write filter skips reads, and undo-from-here restores the files
    for (const [tool, args] of [
      ['write_file', { path: 'rewind_me.js', content: 'const v = 1;\n' }],
      ['read_file', { path: 'rewind_me.js' }],
      ['write_file', { path: 'rewind_me.js', content: 'const v = 2;\n' }],
    ]) {
      await callMcpTool(mcpA.port, mcpA.token, tool, args);
      await sleep(260);
    }
    await waitFor(async () => cdp.evalJson(`(() => {
      const writes = historiqueScene.filter(p => p.type === 'ecrit' && p.chemin === 'rewind_me.js').length;
      const known = ((dernierMcp && dernierMcp.changements) || []).filter(c => !c.annule).length;
      return writes === 2 && known >= 2 ? { writes, known } : null;
    })()`), 15000, 200);
    const rewindRes = await cdp.evalJson(`(async () => {
      const wait = ms => new Promise(r => setTimeout(r, ms));
      const filter = document.querySelector('#tl-filtre');
      const setFilter = v => { filter.value = v; filter.dispatchEvent(new Event('change', { bubbles: true })); };
      const first = historiqueScene.findIndex(p => p.type === 'ecrit' && p.chemin === 'rewind_me.js');
      allerTimeline(first);
      await wait(250);
      const shown = document.querySelector('#ed-code')?.textContent || '';
      // The change list is polled: the button appears once it has caught up with the timeline.
      for (let i = 0; i < 80 && document.querySelector('#tl-rewind').hidden; i++) await wait(100);
      const buttonShown = !document.querySelector('#tl-rewind').hidden;
      setFilter('ecrit');
      document.querySelector('#tl-next').click();
      await wait(100);
      const next = historiqueScene[timelineIdx];
      setFilter('erreur');
      const nextDisabled = document.querySelector('#tl-next').disabled;
      setFilter('');
      allerTimeline(first);
      await wait(100);
      document.querySelector('#tl-rewind').click();
      await wait(600);
      document.querySelector('#btn-confirm-ok').click();
      await wait(2000);
      // Leave the timeline live for the following scenarios.
      document.querySelector('#tl-live').click();
      return { shown, buttonShown, nextType: next && next.type, skipped: historiqueScene.indexOf(next) - first, nextDisabled };
    })()`);
    ok(
      '6d2. Timeline keeps each step content, filters on writes and undoes from a step',
      rewindRes.shown.includes('const v = 1') && !rewindRes.shown.includes('const v = 2') &&
      rewindRes.buttonShown && rewindRes.nextType === 'ecrit' && rewindRes.skipped >= 2 && rewindRes.nextDisabled &&
      !fs.existsSync(path.join(projA, 'rewind_me.js')),
      JSON.stringify({ rewindRes, exists: fs.existsSync(path.join(projA, 'rewind_me.js')) })
    );

    // 6e. Exploration Radar fallback + Anti-stagnation search cursor + UI animations
    const radarRes = await cdp.evalJson(`(() => {
      if (typeof majRadarApercu !== 'function' || typeof synchroniserCurseursActifs !== 'function') {
        return { ok: false, reason: 'helpers_missing' };
      }
      // Ensure preview tab is open in Studio Solo
      const btnApercu = document.querySelector('.insp-tab[data-insp="apercu"]');
      if (btnApercu) btnApercu.click();
      // Simulate active search_files call
      synchroniserCurseursActifs([{ id: 9001, outil: 'search_files', cible: 'src/main.rs', ms: 3200, sessionId: 'sess-radar' }]);
      const vide = document.getElementById('apercu-vide');
      const liveTxt = (document.getElementById('apercu-radar-live')?.textContent || '').trim();
      const hasScanCls = !!vide?.classList.contains('en-scan');
      const treeSearching = !!document.getElementById('pane-arbre')?.classList.contains('en-recherche');
      const curScrute = !!document.querySelector('.agent-curseur.scrute');
      const actBtn = document.getElementById('apercu-radar-activite');
      if (actBtn) actBtn.click();
      const switchedToActivity = document.querySelector('.insp-tab[data-insp="activite"]')?.getAttribute('aria-selected') === 'true';
      // Clear active search
      synchroniserCurseursActifs([]);
      const clearedScan = !vide?.classList.contains('en-scan');
      const clearedTree = !document.getElementById('pane-arbre')?.classList.contains('en-recherche');
      return { ok: true, hasScanCls, liveTxt, treeSearching, curScrute, switchedToActivity, clearedScan, clearedTree };
    })()`);
    ok(
      '6e. Studio Exploration Radar fallback, anti-stagnation search cursor & tree scan highlight',
      Boolean(
        radarRes.ok &&
        radarRes.hasScanCls &&
        radarRes.liveTxt.includes('search_files') &&
        radarRes.treeSearching &&
        radarRes.switchedToActivity &&
        radarRes.clearedScan &&
        radarRes.clearedTree
      ),
      JSON.stringify(radarRes)
    );

    // 6e2. Nothing cut or overlapping in the Studio at the author's window size (screenshot of 2027-01-02)
    await cdp.send('Emulation.setDeviceMetricsOverride', { width: 984, height: 903, deviceScaleFactor: 1, mobile: false });
    await sleep(500);
    const layoutRes = await cdp.evalJson(`(async () => {
      const wait = ms => new Promise(r => setTimeout(r, ms));
      const box = el => el.getBoundingClientRect();
      const cut = el => el.scrollWidth > el.clientWidth + 1;
      const out = {};
      majCarteSpatiale('host', 'C:/elsewhere/file.json');
      const list = document.getElementById('chg-liste');
      document.querySelector('.insp-tab[data-insp="changements"]').click();
      await wait(150);
      const row = list.querySelector('.chg-item');
      if (row) for (let i = 0; i < 40; i++) list.append(row.cloneNode(true));
      out.rowHeight = row ? Math.round(box(row).height) : 0;
      list.replaceChildren(...[...list.children].slice(0, -40));
      document.getElementById('chg-compte').textContent = '128';
      document.getElementById('fil-compte').textContent = '128';
      out.tabsCut = [...document.querySelectorAll('#pane-fil .insp-tab > span:first-child')].filter(cut).map(e => e.textContent);
      const strip = box(document.getElementById('mcp-direct'));
      const map = box(document.getElementById('studio-map'));
      out.mapBelowStrip = map.top >= strip.bottom;
      out.chipsInside = [...document.querySelectorAll('#mcp-direct .agent')].every(a => {
        const r = box(a);
        return r.top >= strip.top && r.bottom <= strip.bottom && a.querySelector('b').getBoundingClientRect().top >= r.top && a.querySelector('small, b').getBoundingClientRect().bottom <= r.bottom;
      });
      out.barCut = [...document.querySelectorAll('#studio-timeline button, #studio-timeline select')].filter(e => e.offsetWidth && !e.closest('.tl-popover') && cut(e)).map(e => e.id);
      document.getElementById('filmer').click();
      await wait(80);
      const pop = box(document.getElementById('film-pop'));
      out.menuInside = pop.left >= 0 && pop.right <= innerWidth && pop.top >= 0 && pop.bottom <= innerHeight;
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
      out.menuClosedByEscape = document.getElementById('film-pop').hidden;
      const pill = document.getElementById('barre-agents-pill');
      pill.hidden = false; pill.classList.add('au-travail');
      out.pillClickable = getComputedStyle(pill).pointerEvents !== 'none' && getComputedStyle(pill, '::before').content === 'none';
      out.one = t('ui.studio.calls_count', { count: 1 });
      out.many = t('ui.studio.calls_count', { count: 12 });
      // Three agents on the same line: no label on top of another, none over the bottom bar
      const anim = ANIME; const target = document.querySelector('#editeur');
      for (const id of ['lay-a', 'lay-b', 'lay-c']) {
        infoSession(id).label = id; infoSession(id).baseLabel = id;
        await deplacerCurseurVers(target, 'A long sentence about a very long file name.json', false, true, id);
      }
      await wait(400);
      const labels = [...document.querySelectorAll('#agent-curseurs .agent-bulle')].map(box);
      out.labels = labels.length;
      out.overlaps = labels.filter((a, i) => labels.some((b, j) => j > i && a.left < b.right - 1 && a.right > b.left + 1 && a.top < b.bottom - 1 && a.bottom > b.top + 1)).length;
      const bar = box(document.getElementById('studio-timeline'));
      out.labelsOverBar = labels.filter(l => l.bottom > bar.top).length;
      for (const id of ['lay-a', 'lay-b', 'lay-c']) sessionMetaMap.delete(id);
      effacerCurseurs();
      definirVisibiliteMinimap(false);
      carteFermeeManuellement = false;
      out.pageOverflow = document.documentElement.scrollWidth > innerWidth;
      // A chain of single folders is one row
      const saved = racine;
      racine = { el: document.createElement('div'), enfants: new Map() };
      ajouterFichier('one/two/three/four/file.txt', false, true);
      ajouterFichier('flat/a.txt', false, true); ajouterFichier('flat/b.txt', false, true);
      compacterArbre();
      out.rows = [...racine.el.querySelectorAll('details:not(.relais) > summary')].map(x => x.textContent.replace(/^\\S+ /, ''));
      racine = saved;
      return out;
    })()`);
    await cdp.send('Emulation.setDeviceMetricsOverride', { width: 390, height: 800, deviceScaleFactor: 1, mobile: false });
    await sleep(500);
    const narrowRes = await cdp.evalJson(`(() => {
      const nav = document.querySelector('.barre .onglets');
      const tabs = [...nav.querySelectorAll('button')].filter(b => b.offsetWidth).map(b => b.getBoundingClientRect());
      const right = [...document.querySelector('.barre-droite').children].filter(e => e.offsetWidth).map(e => e.getBoundingClientRect());
      const box = nav.getBoundingClientRect();
      return {
        tabs: tabs.length,
        outside: tabs.filter(b => b.left < box.left - 1 || b.right > box.right + 1).length,
        covered: right.filter(e => tabs.some(b => e.left < b.right - 1 && e.right > b.left + 1)).length,
        pageOverflow: document.documentElement.scrollWidth > innerWidth,
      };
    })()`);
    await cdp.send('Emulation.clearDeviceMetricsOverride');
    await sleep(300);
    ok('6e3. At 390 px wide, every main tab is whole and nothing covers it',
      narrowRes.tabs >= 5 && !narrowRes.outside && !narrowRes.covered && !narrowRes.pageOverflow, JSON.stringify(narrowRes));
    ok(
      '6e2. Studio at 984x903: readable change rows, whole tabs, strip and zone map apart, cursor labels apart, clickable agents pill, record menu on screen',
      layoutRes.rowHeight >= 30 && !layoutRes.tabsCut.length && layoutRes.mapBelowStrip && layoutRes.chipsInside &&
        !layoutRes.barCut.length && layoutRes.menuInside && layoutRes.menuClosedByEscape && layoutRes.pillClickable &&
        /^1 (call|appel)$/.test(layoutRes.one) && /^12 (calls|appels)$/.test(layoutRes.many) &&
        layoutRes.labels >= 3 && !layoutRes.overlaps && !layoutRes.labelsOverBar && !layoutRes.pageOverflow &&
        layoutRes.rows.join('|') === '…/two/three/four|flat',
      JSON.stringify(layoutRes)
    );

    // 6f. Recordings Library Dock (no forced modal on stop, close != delete), Saved Sessions Archive Mode & Record Replay
    const videoSessionsRes = await cdp.evalJson(`(async () => {
      const origGdm = navigator.mediaDevices && navigator.mediaDevices.getDisplayMedia;
      const origMR = window.MediaRecorder;
      const origFfmpeg = aFfmpeg;
      const origCrop = window.CropTarget;
      const croppedTo = [];
      const sleepMs = ms => new Promise(r => setTimeout(r, ms));
      try {
        // Disable FFmpeg for mock dummy blob bytes so server stores raw cleanly without FFmpeg error
        aFfmpeg = false;
        window.CropTarget = { fromElement: async el => ({ id: el.id }) };
        const fakeTrack = {
          kind: 'video',
          stop() {},
          getSettings() { return { width: 1280, height: 720 }; },
          addEventListener() {},
          async cropTo(target) { croppedTo.push(target.id); },
        };
        const fakeStream = { getVideoTracks: () => [fakeTrack], getTracks: () => [fakeTrack] };
        if (!navigator.mediaDevices) navigator.mediaDevices = {};
        navigator.mediaDevices.getDisplayMedia = async () => fakeStream;
        class FakeMediaRecorder {
          constructor(stream, opts) {
            this.state = 'inactive';
            this.mimeType = (opts && opts.mimeType) || 'video/webm';
            this.ondataavailable = null;
            this.onstop = null;
            this.onerror = null;
          }
          start() {
            this.state = 'recording';
            setTimeout(() => {
              if (this.ondataavailable) this.ondataavailable({ data: new Blob(['mock-video-bytes-123456'], { type: this.mimeType }) });
            }, 30);
          }
          stop() {
            if (this.state === 'inactive') return;
            this.state = 'inactive';
            if (this.ondataavailable) this.ondataavailable({ data: new Blob(['mock-video-tail-789'], { type: this.mimeType }) });
            if (this.onstop) this.onstop();
          }
          pause() { this.state = 'paused'; }
          resume() { this.state = 'recording'; }
          static isTypeSupported() { return true; }
        }
        window.MediaRecorder = FakeMediaRecorder;

        // 1) Start and stop a live recording -> must NOT force #film-modal, must appear in Recordings library
        document.getElementById('filmer').click();
        await sleepMs(60);
        const menuOpened = !document.getElementById('film-pop').hidden;
        document.getElementById('filmer-direct').click();
        await sleepMs(120);
        const menuClosedWhileFilming = document.getElementById('film-pop').hidden && !document.getElementById('filmer').offsetWidth;
        const recRunning = !!document.body.classList.contains('filme');
        document.getElementById('filmer-stop').click();
        await sleepMs(450);
        const modalForcedOnStop = !document.getElementById('film-modal').hidden;
        document.getElementById('btn-enregistrements').click();
        await sleepMs(250);
        const dockVisible = !document.getElementById('recordings-dock').hidden;
        const cardsBeforeClose = document.querySelectorAll('#recordings-list .rec-card').length;
        const firstId = document.querySelector('#recordings-list .rec-card')?.dataset?.recId || '';

        // 2) Open preview modal explicitly, click backdrop -> closes modal WITHOUT deleting the recording
        if (firstId) ouvrirModalFilmParId(firstId);
        await sleepMs(100);
        const modalOpenedExplicit = !document.getElementById('film-modal').hidden;
        document.getElementById('film-modal').click();
        await sleepMs(150);
        const modalClosedByBackdrop = document.getElementById('film-modal').hidden;
        await chargerEnregistrements();
        const stillExistsAfterBackdrop = recordingsList.some(r => r.id === firstId);
        // Close dock too
        ouvrirDockEnregistrements(false);

        // 3) Saved sessions: save current session, enter Archive mode, return to Live without loss
        document.getElementById('btn-sessions-archive').click();
        await sleepMs(250);
        document.getElementById('sessions-save-title').value = 'QA Archive Check';
        document.getElementById('sessions-save-go').click();
        for (let i = 0; i < 30 && (savedSessionsList.length === 0 || !document.querySelector('#sessions-archive-list .session-arch-item .principal')); i++) await sleepMs(100);
        const savedCount = savedSessionsList.length;
        const savedId = savedSessionsList[0]?.id || '';
        const loadBtn = document.querySelector('#sessions-archive-list .session-arch-item .principal');
        if (loadBtn) loadBtn.click();
        for (let i = 0; i < 30 && document.getElementById('studio-timeline')?.dataset?.mode !== 'archive'; i++) await sleepMs(100);
        const inArchiveMode = document.getElementById('studio-timeline')?.dataset?.mode === 'archive';
        const archiveBadgeVisible = !document.getElementById('tl-archive-badge')?.hidden;
        const liveBtnTxtInArchive = (document.getElementById('tl-live')?.textContent || '').trim();

        // 4) Record replay from Archive mode (speed 4x) -> auto-stops at end and adds replay recording to library
        const recCountBeforeReplay = recordingsList.length;
        document.getElementById('filmer').click();
        await sleepMs(100);
        const replayPopOpen = !document.getElementById('film-pop').hidden && /\\d/.test(document.getElementById('film-replay-info').textContent);
        document.getElementById('replay-rec-speed').value = '4';
        document.getElementById('filmer-replay-go').click();
        const deadline = Date.now() + 9000;
        while (Date.now() < deadline) {
          if (recordingsList.length > recCountBeforeReplay && !film) break;
          await sleepMs(150);
        }
        const replayRecAdded = recordingsList.length > recCountBeforeReplay;
        const replayRecMode = recordingsList[0]?.mode || '';
        const modalForcedOnReplay = !document.getElementById('film-modal').hidden;

        // 5) Return to Live from Archive mode cleanly
        document.getElementById('tl-live').click();
        await sleepMs(200);
        const backToLiveMode = document.getElementById('studio-timeline')?.dataset?.mode === 'live';
        const archiveBadgeHiddenAfter = !!document.getElementById('tl-archive-badge')?.hidden;

        // Cleanup created recordings and saved session
        for (const r of recordingsList.slice()) {
          await actionEnregistrement('delete', r.id);
        }
        if (savedId) await actionSessionArchive('delete', savedId);

        return {
          ok: true,
          recRunning,
          menuOpened,
          menuClosedWhileFilming,
          croppedTo,
          modalForcedOnStop,
          dockVisible,
          cardsBeforeClose,
          modalOpenedExplicit,
          modalClosedByBackdrop,
          stillExistsAfterBackdrop,
          savedCount,
          inArchiveMode,
          archiveBadgeVisible,
          liveBtnTxtInArchive,
          replayPopOpen,
          replayRecAdded,
          replayRecMode,
          modalForcedOnReplay,
          backToLiveMode,
          archiveBadgeHiddenAfter,
        };
      } finally {
        aFfmpeg = origFfmpeg;
        window.CropTarget = origCrop;
        if (navigator.mediaDevices) navigator.mediaDevices.getDisplayMedia = origGdm;
        window.MediaRecorder = origMR;
      }
    })()`);
    ok(
      '6f. Recordings library dock (no forced modal, close != delete), Saved Sessions Archive mode & synchronized Record Replay',
      Boolean(
        videoSessionsRes.ok &&
        videoSessionsRes.recRunning &&
        videoSessionsRes.menuOpened &&
        videoSessionsRes.menuClosedWhileFilming &&
        videoSessionsRes.croppedTo.length >= 2 && videoSessionsRes.croppedTo.every(id => id === 'studio-shell') &&
        !videoSessionsRes.modalForcedOnStop &&
        videoSessionsRes.dockVisible &&
        videoSessionsRes.cardsBeforeClose >= 1 &&
        videoSessionsRes.modalOpenedExplicit &&
        videoSessionsRes.modalClosedByBackdrop &&
        videoSessionsRes.stillExistsAfterBackdrop &&
        videoSessionsRes.savedCount >= 1 &&
        videoSessionsRes.inArchiveMode &&
        videoSessionsRes.archiveBadgeVisible &&
        videoSessionsRes.replayPopOpen &&
        videoSessionsRes.replayRecAdded &&
        videoSessionsRes.replayRecMode === 'replay' &&
        !videoSessionsRes.modalForcedOnReplay &&
        videoSessionsRes.backToLiveMode &&
        videoSessionsRes.archiveBadgeHiddenAfter
      ),
      JSON.stringify(videoSessionsRes)
    );

    // 6g. Studio Multi unified timeline rewind, step scrubber, replay & return to live
    await callMcpTool(mcpB.port, mcpB.token, 'write_file', { path: 'multi_tl_b1.js', content: 'export const b = 1;\n' });
    await sleep(160);
    await callMcpTool(mcpA.port, mcpA.token, 'write_file', { path: 'multi_tl_a1.js', content: 'export const a = 1;\n' });
    await sleep(160);
    await callMcpTool(mcpB.port, mcpB.token, 'write_file', { path: 'multi_tl_b2.js', content: 'export const b = 2;\n' });
    await sleep(220);

    const multiTlRes = await cdp.evalJson(`(async () => {
      const wait = ms => new Promise(r => setTimeout(r, ms));
      document.querySelector('[data-onglet="studio"]')?.click();
      await wait(120);
      document.querySelector('#studio-vue-multi')?.click();
      await wait(350);
      if (typeof sonderMultiMaintenant === 'function') sonderMultiMaintenant();
      const deadline = Date.now() + 8000;
      while (Date.now() < deadline) {
        if (typeof multiTimeline !== 'undefined' && multiTimeline.length >= 2) break;
        await wait(150);
      }
      const scrub = document.querySelector('#tl-scrub-group');
      const rng = document.querySelector('#tl-range');
      const prevBtn = document.querySelector('#tl-prev');
      const liveBtn = document.querySelector('#tl-live');
      const bar = document.querySelector('#studio-timeline');
      const scrubVisible = Boolean(scrub && getComputedStyle(scrub).display !== 'none');
      const total = Number(rng?.max || 0) + 1;
      const beforeVal = Number(rng?.value || 0);
      if (prevBtn && !prevBtn.disabled) prevBtn.click();
      await wait(120);
      const afterPrevVal = Number(rng?.value || 0);
      const modeAfterPrev = bar?.dataset?.mode || '';
      const focusedTiles = document.querySelectorAll('.multi-tile.multi-tl-focus').length;
      const infoTxt = document.querySelector('#tl-info')?.textContent.trim() || '';
      if (liveBtn) liveBtn.click();
      await wait(120);
      const modeAfterLive = bar?.dataset?.mode || '';
      const focusedAfterLive = document.querySelectorAll('.multi-tile.multi-tl-focus').length;
      document.querySelector('#studio-vue-solo')?.click();
      await wait(150);
      return {
        scrubVisible,
        total,
        beforeVal,
        afterPrevVal,
        modeAfterPrev,
        focusedTiles,
        infoTxt,
        modeAfterLive,
        focusedAfterLive,
      };
    })()`);
    ok(
      '6g. Studio Multi unified timeline scrubber rewinds across tiles, highlights active tile, and returns cleanly to Live',
      Boolean(
        multiTlRes &&
        multiTlRes.scrubVisible &&
        multiTlRes.total >= 2 &&
        multiTlRes.afterPrevVal < multiTlRes.beforeVal &&
        multiTlRes.modeAfterPrev === 'replay' &&
        multiTlRes.focusedTiles === 1 &&
        multiTlRes.modeAfterLive === 'live' &&
        multiTlRes.focusedAfterLive === 0
      ),
      JSON.stringify(multiTlRes)
    );

    // 6h. Live agent inactivity indicator & configurable idle alert threshold (Display popover + banner)
    const idleAlertRes = await cdp.evalJson(`(async () => {
      const wait = ms => new Promise(r => setTimeout(r, ms));
      const inp = document.querySelector('#ed-idle-alert-min');
      const initVal = inp ? inp.value : null;
      const prevMcp = typeof dernierMcp !== 'undefined' ? dernierMcp : null;
      const fakeIdleIso = new Date(Date.now() - 420 * 1000).toISOString();
      const fakeMcp = {
        enMarche: true,
        port: (prevMcp && prevMcp.port) || 9599,
        dossier: (prevMcp && prevMcp.dossier) || 'D:/tmp/demo-idle',
        enCours: [],
        derniers: [{ id: 1, ts: fakeIdleIso, outil: 'edit_file', ok: true }],
        sessions: [{
          id: 'sess-idle-qa',
          label: 'Gemini',
          displayName: 'Gemini · QA Idle',
          calls: 4,
          errors: 0,
          active: 0,
          idleSec: 420,
          lastTool: 'edit_file',
          lastActionAt: fakeIdleIso,
        }],
      };
      dernierMcp = fakeMcp;
      // 1. Default threshold (5 min): 7 min idle must show alert banner + warn class on #live-statut
      // Read synchronously right after render so live SSE/poll ticks cannot overwrite fakeMcp mid-assertion.
      if (typeof arreterReflexion === 'function') arreterReflexion(false);
      evaluerAlertesBlocage(fakeMcp);
      majStatutLive(false, []);
      const box = document.querySelector('#bandeau-bloque');
      const liveStatut = document.querySelector('#live-statut');
      const liveTxt = document.querySelector('#live-texte')?.textContent.trim() || '';
      const bannerVisible5m = Boolean(box && !box.hidden && /7m/i.test(box.textContent || '') && /edit_file/.test(box.textContent || ''));
      const liveShows7m = /7m/i.test(liveTxt);
      const liveHasWarn5m = Boolean(liveStatut && liveStatut.classList.contains('inactif-alerte'));

      // 2. Raise threshold to 10 min via UI input: alert must disappear and persist to localStorage
      dernierMcp = fakeMcp;
      if (inp) {
        inp.value = '10';
        inp.dispatchEvent(new Event('change', { bubbles: true }));
      }
      const saved10 = localStorage.getItem('agent_idle_alert_min');
      const bannerHidden10m = Boolean(box && box.hidden);
      const liveWarnCleared10m = Boolean(liveStatut && !liveStatut.classList.contains('inactif-alerte'));

      // 3. Restore default 5 min and previous MCP state
      if (inp) {
        inp.value = '5';
        inp.dispatchEvent(new Event('change', { bubbles: true }));
      }
      if (prevMcp) {
        dernierMcp = prevMcp;
        evaluerAlertesBlocage(prevMcp);
        majStatutLive(false, []);
      }
      await wait(60);
      return {
        initVal,
        liveTxt,
        bannerVisible5m,
        liveShows7m,
        liveHasWarn5m,
        saved10,
        bannerHidden10m,
        liveWarnCleared10m,
      };
    })()`);
    ok(
      '6h. Live agent inactivity indicator & configurable idle alert threshold (#ed-idle-alert-min default 5m, live 7m banner + clear at 10m)',
      Boolean(
        idleAlertRes &&
        idleAlertRes.initVal === '5' &&
        idleAlertRes.bannerVisible5m &&
        idleAlertRes.liveShows7m &&
        idleAlertRes.liveHasWarn5m &&
        idleAlertRes.saved10 === '10' &&
        idleAlertRes.bannerHidden10m &&
        idleAlertRes.liveWarnCleared10m
      ),
      JSON.stringify(idleAlertRes)
    );

    // 6i. In-window notices, driven like a user: real /api/notify, real clicks
    const uiToken = new URL(ui.url).searchParams.get('t');
    const notify = (body, extra = {}) => fetch(`http://127.0.0.1:${ui.port}/api/notify`, {
      method: 'POST',
      headers: { 'X-Token': uiToken, 'Content-Type': 'application/json' },
      body: JSON.stringify({ title: 'QA alert', body, ...extra }),
    });
    const noticesVues = () => cdp.evalJson(`[...document.querySelectorAll('#notices .notice')].map(e => (e.textContent.match(/notice-\\d/) || [''])[0]).filter(Boolean)`);
    const clicNotice = n => cdp.evalJson(`(() => { [...document.querySelectorAll('#notices .notice')].find(e => e.textContent.includes('notice-${n}'))?.querySelector('button').click(); return true; })()`);
    for (let i = 1; i <= 5; i++) await notify(`notice-${i}`);
    const vues5 = await waitFor(async () => { const v = await noticesVues(); return v.includes('notice-5') ? v : null; }, 9000, 200);
    await clicNotice(5);
    await sleep(150);
    const apresFermeture = await noticesVues();
    const recouverts = await cdp.evalJson(`(() => {
      const z = document.querySelector('#notices').getBoundingClientRect();
      return [...document.querySelectorAll('button, a, input, select, textarea')]
        .filter(e => !e.closest('#notices') && e.checkVisibility())
        .filter(e => { const r = e.getBoundingClientRect(); return r.width && r.right > z.left + 1 && r.left < z.right - 1 && r.bottom > z.top + 1 && r.top < z.bottom - 1; })
        .map(e => e.id || e.className);
    })()`);
    await cdp.send('Page.reload');
    const apresRechargement = await waitFor(async () => { const v = await noticesVues().catch(() => []); return v.length ? v : null; }, 15000, 200);
    ok(
      '6i. In-window notices: newest first, closing one keeps the older ones, none covers a control, a reload keeps them',
      vues5[0] === 'notice-5' && apresFermeture.join() === 'notice-4,notice-3,notice-2,notice-1' && recouverts.length === 0
        && apresRechargement.join() === apresFermeture.join(),
      JSON.stringify({ vues5, apresFermeture, recouverts, apresRechargement })
    );

    // 6j. The outlined card is the agent the alert is about, not one whose name looks alike
    await notify("Menu 2 n'a plus agi", { session: 'qa-sid-2' });
    await waitFor(() => cdp.evalJson(`(document.querySelector('#notices')?.textContent || '').includes('Menu 2')`), 9000, 200);
    const marquees = await cdp.evalJson(`(() => {
      for (const [sid, title] of [['qa-sid-1', 'Menu'], ['qa-sid-2', 'Menu 2']]) {
        sessionMetaMap.set(sid, { id: sid, title, label: title, idleSec: 600 });
        const el = document.createElement('div');
        el.dataset.sid = sid;
        document.body.append(el);
      }
      marquerAgents();
      const res = [...document.querySelectorAll('.alerte-agent')].map(e => e.dataset.sid);
      for (const sid of ['qa-sid-1', 'qa-sid-2']) { sessionMetaMap.delete(sid); document.querySelector('[data-sid="' + sid + '"]').remove(); }
      return res;
    })()`);
    ok('6j. An alert outlines only its own agent, even with look-alike names', marquees.join() === 'qa-sid-2', JSON.stringify(marquees));

    // 6k. An alert already shown by a top banner is not repeated below, and is over once seen
    const doublon = await cdp.evalJson(`(() => {
      const mcp = { enMarche: true, dossier: 'D:/qa', port: 1, enCours: [], derniers: [], sessions: [{ id: 'qa-idle', label: 'QA', calls: 2, active: 0, idleSec: 900, lastTool: 'grep' }] };
      const focus = document.hasFocus;
      const essai = vu => {
        const id = Date.now() + (vu ? 1 : 0);
        document.hasFocus = () => vu;
        noticesServeur = [{ id, title: 'idle', body: 'b', key: 'idle:1:qa-idle:2', session: 'qa-idle' }];
        evaluerAlertesBlocage(mcp);
        const pendant = noticesOuvertes().filter(n => n.id === id).length;
        evaluerAlertesBlocage({ enMarche: false });
        return [pendant, noticesOuvertes().filter(n => n.id === id).length];
      };
      const res = { absent: essai(false), vu: essai(true) };
      document.hasFocus = focus;
      noticesServeur = [];
      evaluerAlertesBlocage(dernierMcp);
      return res;
    })()`);
    ok(
      '6k. A notice waits while its banner shows, comes back if nobody saw it, and is over once seen',
      doublon.absent.join() === '0,1' && doublon.vu.join() === '0,0',
      JSON.stringify(doublon)
    );

    // 6l. Many alerts never push the Studio: one line, the rest opens over the page, and what was seen leaves
    const pile = await cdp.evalJson(`(async () => {
      const pause = ms => new Promise(r => setTimeout(r, ms));
      const agents = n => ({ enMarche: true, dossier: 'D:/qa', port: 7, enCours: [], derniers: [],
        sessions: Array.from({ length: n }, (_, i) => ({ id: 'pile-' + i, label: 'Agent ' + i, calls: 3, active: 0, idleSec: 900, lastTool: 'grep' })) });
      const focus = document.hasFocus;
      const vrai = dernierMcp;
      const visible = e => e.checkVisibility() && e.getBoundingClientRect().height > 0;
      const mesure = () => ({
        haut: Math.round(document.querySelector('.panneau:not([hidden])').getBoundingClientRect().top),
        lignes: [...document.querySelectorAll('#alertes-fil .bloque-item')].filter(visible).length,
        plus: document.querySelector('#btn-alertes-plus').textContent,
      });
      const montrer = n => { dernierMcp = agents(n); evaluerAlertesBlocage(dernierMcp); };
      fermerNotices(noticesOuvertes());
      noticesServeur = [];
      afficherNotices();
      montrer(1);
      const une = mesure();
      montrer(12);
      const douze = mesure();
      document.querySelector('#btn-alertes-plus').click();
      const ouvert = mesure();
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
      const replie = mesure();
      document.hasFocus = () => false;
      for (let i = 0; i < 20; i++) vieillirAlertes(3000);
      const nonVues = document.querySelectorAll('#bandeau-bloque .bloque-item').length;
      document.hasFocus = () => true;
      for (let i = 0; i < 7; i++) vieillirAlertes(3000);
      const uneVue = document.querySelectorAll('#bandeau-bloque .bloque-item').length;
      for (let i = 0; i < 90; i++) vieillirAlertes(3000);
      const toutesVues = document.querySelectorAll('#bandeau-bloque .bloque-item').length;
      dernierMcp = { ...agents(1), sessions: [], tunnelErreur: 'down' };
      evaluerAlertesBlocage(dernierMcp);
      for (let i = 0; i < 20; i++) vieillirAlertes(3000);
      const panneReste = document.querySelectorAll('#bandeau-bloque .bloque-item').length;
      dernierMcp = { ...agents(0), sessions: agents(6).sessions.map(s => ({ ...s, calls: 4 })) };
      evaluerAlertesBlocage(dernierMcp);
      const reprises = document.querySelectorAll('#bandeau-bloque .bloque-item').length;
      document.querySelector('#btn-alertes-fermer').click();
      const fermees = document.querySelector('#alertes-fil').hidden;
      const gardees = JSON.parse(localStorage.getItem('rebound.alertesIgnorees')).includes('idle:7:pile-5:4');
      document.hasFocus = focus;
      dernierMcp = vrai;
      evaluerAlertesBlocage(vrai);
      await pause(50);
      return { une, douze, ouvert, replie, nonVues, uneVue, toutesVues, panneReste, reprises, fermees, gardees };
    })()`);
    ok(
      '6l. Twelve alerts take the height of one, open over the page, leave once seen, wait while unseen; a broken link stays',
      pile.une.lignes === 1 && pile.douze.lignes === 1 && pile.douze.plus === '+11'
        && pile.ouvert.lignes === 12 && pile.replie.lignes === 1
        && [pile.douze, pile.ouvert, pile.replie].every(m => m.haut === pile.une.haut)
        && pile.nonVues === 12 && pile.uneVue === 11 && pile.toutesVues === 0 && pile.panneReste === 1
        && pile.reprises === 6 && pile.fermees && pile.gardees,
      JSON.stringify(pile)
    );
    if (process.env.QA_CAPTURE_DIR) {
      fs.mkdirSync(process.env.QA_CAPTURE_DIR, { recursive: true });
      const photo = async (nom, code) => {
        await cdp.evalJson(`(() => { ${code}; return true; })()`);
        const shot = await cdp.send('Page.captureScreenshot', { format: 'png' });
        fs.writeFileSync(path.join(process.env.QA_CAPTURE_DIR, nom), Buffer.from(shot.data, 'base64'));
      };
      const agents = `evaluerAlertesBlocage({ enMarche: true, dossier: 'D:/qa', port: 8, enCours: [], derniers: [],
        sessions: Array.from({ length: 12 }, (_, i) => ({ id: 'photo-' + i, label: 'Agent ' + i, calls: 3, active: 0, idleSec: 900, lastTool: 'grep' })) })`;
      await photo('alertes-pliees.png', `ouvrirOnglet('studio'); ${agents}`);
      await photo('alertes-ouvertes.png', `${agents}; deplierAlertes(true)`);
      await cdp.evalJson(`(() => { deplierAlertes(false); evaluerAlertesBlocage(dernierMcp); return true; })()`);
    }

    await verifierDefauts();

    // 7. Zero uncaught exceptions, console errors, or failed HTTP requests
    ok(
      '7. Zero uncaught JS exceptions, console errors, or failed local HTTP requests across entire session',
      pageExceptions.length === 0 && consoleErrors.length === 0 && failedHttp.length === 0,
      JSON.stringify({ pageExceptions, consoleErrors, failedHttp })
    );
  } catch (err) {
    ok('Browser QA runner completed without harness error', false, `${err.message} | exceptions=${JSON.stringify(pageExceptions)} | console=${JSON.stringify(consoleErrors)} | http=${JSON.stringify(failedHttp)}`);
  } finally {
    if (cdp) {
      try { await cdp.send('Browser.close'); } catch {}
      cdp.close();
    }
    for (const p of procs) killProc(p);
    await sleep(250);
    try { fs.rmSync(tmpRoot, { recursive: true, force: true }); } catch {}
    console.log(results.join('\n'));
    process.exit(results.some(r => r.startsWith('FAIL')) ? 1 : 0);
  }
})();
