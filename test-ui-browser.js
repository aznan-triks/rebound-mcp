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
  const profileDir = path.join(tmpRoot, 'browser-profile');
  fs.mkdirSync(binDir, { recursive: true });
  fs.mkdirSync(homeDir, { recursive: true });
  fs.mkdirSync(projA, { recursive: true });
  fs.mkdirSync(projB, { recursive: true });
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
    await cdp.evalJson(`(() => { const b = document.querySelector('#guide-skip'); if (b && !document.querySelector('#modal-guide')?.hidden) b.click(); return true; })()`);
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
    await cdp.evalJson(`(() => { const b = document.querySelector('#guide-skip'); if (b && !document.querySelector('#modal-guide')?.hidden) b.click(); return true; })()`);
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
      const resetHiddenAfter = document.querySelector('#studio-multi-reset')?.hidden === true;
      const autoColRestored = document.querySelector('[data-multi-cols="auto"]')?.getAttribute('aria-pressed') === 'true';

      return {
        activeOnPressed, activeOnTiles, activeOnHasBeta,
        emptyVisible, emptyCols, emptyNoScroll,
        activeOffPressed, activeOffTiles,
        colsPressed, rowsPressed, col1Pressed, resetShown, resetHiddenAfter, autoColRestored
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
        multiToolbarRes.resetHiddenAfter &&
        multiToolbarRes.autoColRestored,
      JSON.stringify(multiToolbarRes)
    );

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
      return { totalCats: catBtns.length, switched, searchOk };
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
      '6. Settings tab (categories + search), Projects tab, and Command Palette render and toggle cleanly',
      settingsRes.visible && settingsRes.inputs >= 10 && settingsCatsRes.totalCats >= 4 && settingsCatsRes.switched >= 4 && settingsCatsRes.searchOk && modalsRes.projectsVisible && modalsRes.palOpen && modalsRes.palClosed,
      JSON.stringify({ settingsRes, settingsCatsRes, modalsRes })
    );

    // 6b. 4-Step Setup Guide opens visibly (opacity=1 even when unfocused), walks all 4 steps & shows Tailscale guidance
    const guideRes = await cdp.evalJson(`(async () => {
      document.querySelector('[data-onglet="reglages"]')?.click();
      await new Promise(r => setTimeout(r, 120));
      document.querySelector('#btn-nav-guide')?.click();
      await new Promise(r => setTimeout(r, 250));
      const modal = document.querySelector('#modal-guide');
      const opened = modal?.hidden === false;
      const opacity = modal ? Number(getComputedStyle(modal).opacity) : 0;
      document.querySelector('[data-guide-step="2"]')?.click();
      await new Promise(r => setTimeout(r, 120));
      document.querySelector('[data-guide-tunnel="funnel"]')?.click();
      await new Promise(r => setTimeout(r, 120));
      const tsVisible = document.querySelector('#guide-ts-opts')?.hidden === false;
      document.querySelector('[data-guide-step="3"]')?.click();
      await new Promise(r => setTimeout(r, 120));
      const step4Visible = document.querySelector('[data-guide-page="3"]')?.hidden === false;
      document.querySelector('#guide-fermer')?.click();
      await new Promise(r => setTimeout(r, 100));
      return {
        opened,
        opacity,
        tsVisible,
        step4Visible,
        closed: modal?.hidden === true,
      };
    })()`);
    ok(
      '6b. 4-Step Setup Guide renders visibly (opacity=1), navigates steps, shows Tailscale checklist, and closes cleanly',
      guideRes.opened && guideRes.opacity >= 0.99 && guideRes.tsVisible && guideRes.step4Visible && guideRes.closed,
      JSON.stringify(guideRes)
    );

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
