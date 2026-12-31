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
        'C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe',
        'C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe',
        'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe',
        'C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe',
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

async function waitFor(fn, timeoutMs = 15000, stepMs = 120) {
  const deadline = Date.now() + timeoutMs;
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
      }, 15000);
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
    const motionState = `(async () => {
      document.querySelector('[data-onglet="reglages"]')?.click();
      await new Promise(r => setTimeout(r, 80));
      document.querySelector('[data-onglet="studio"]')?.click();
      let opacity = 0;
      for (let i = 0; i < 24; i++) {
        await new Promise(r => setTimeout(r, 50));
        const panel = document.querySelector('.panneau:not([hidden])');
        opacity = panel ? Number(getComputedStyle(panel).opacity) : 0;
        if (opacity >= 0.99) break;
      }
      return { reduced: document.body.classList.contains('animations-reduites'), opacity };
    })()`;
    await cdp.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] });
    const motionOff = await cdp.evalJson(motionState);
    await cdp.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'no-preference' }] });
    const motionOn = await cdp.evalJson(motionState);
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
        for (let i = 0; i < 80 && !pret(); i++) await new Promise(r => setTimeout(r, 100));
      };
      document.querySelector('[data-onglet="studio"]')?.click();
      await open('pic.png', () => document.querySelector('#ed-code img')?.naturalWidth > 0);
      const imageWidth = document.querySelector('#ed-code img')?.naturalWidth || 0;
      await open('big.rs', () => document.querySelector('#ed-code').textContent.includes('big'));
      const text = document.querySelector('#ed-code').textContent;
      return { imageWidth, rustShown: text.includes('big'), start: text.slice(0, 120) };
    })()`);
    ok('6b3. Editor renders an image and a large Rust file', viewer.imageWidth > 0 && viewer.rustShown, JSON.stringify(viewer));

    // 6c. Changelog modal: technical details unchecked by default, tech block hidden, summaries present,
    // no internal decision IDs (D-0xxx) in non-technical view, pagination & < 100ms open/filter perf on 50 releases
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

      const tOpen0 = performance.now();
      if (typeof window.ouvrirModalChangelog === 'function') window.ouvrirModalChangelog();
      await new Promise(r => requestAnimationFrame(() => r()));
      const openMs = Math.round((performance.now() - tOpen0) * 100) / 100;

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
        changelogRes.openMs < (process.env.CI ? 300 : 100) && // slow shared runners
        changelogRes.filterMs < (process.env.CI ? 300 : 100) &&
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
        document.querySelector('#studio-vue-solo')?.click();
        await wait(140);
        const soloRects = snap();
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
        const multiRects = snap();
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

    // 6f. Recordings Library Dock (no forced modal on stop, close != delete), Saved Sessions Archive Mode & Record Replay
    const videoSessionsRes = await cdp.evalJson(`(async () => {
      const origGdm = navigator.mediaDevices && navigator.mediaDevices.getDisplayMedia;
      const origMR = window.MediaRecorder;
      const origFfmpeg = aFfmpeg;
      const sleepMs = ms => new Promise(r => setTimeout(r, ms));
      try {
        // Disable FFmpeg for mock dummy blob bytes so server stores raw cleanly without FFmpeg error
        aFfmpeg = false;
        const fakeTrack = {
          kind: 'video',
          stop() {},
          getSettings() { return { width: 1280, height: 720 }; },
          addEventListener() {},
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
        await sleepMs(120);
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
        document.getElementById('filmer-replay').click();
        await sleepMs(100);
        const replayPopOpen = !document.getElementById('replay-rec-pop').hidden;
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
        if (navigator.mediaDevices) navigator.mediaDevices.getDisplayMedia = origGdm;
        window.MediaRecorder = origMR;
      }
    })()`);
    ok(
      '6f. Recordings library dock (no forced modal, close != delete), Saved Sessions Archive mode & synchronized Record Replay',
      Boolean(
        videoSessionsRes.ok &&
        videoSessionsRes.recRunning &&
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
  }

  console.log(results.join('\n'));
  process.exit(results.some(r => r.startsWith('FAIL')) ? 1 : 0);
})();
