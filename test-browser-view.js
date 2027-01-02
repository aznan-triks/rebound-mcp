// The Browser tab, used as a person does: an "everyday" browser already open with its pages, linked to a throwaway
// rebound-mcp, and the rebound-mcp window in a second browser. Real clicks and keys go into the picture; the result
// is read in the everyday browser itself.
// Usage: node test-browser-view.js [path to the rebound-mcp binary]. REBOUND_QA_SHOTS=<folder> keeps pictures.
'use strict';
const { spawn, spawnSync } = require('child_process');
const fs = require('fs');
const http = require('http');
const net = require('net');
const os = require('os');
const path = require('path');

const sleep = ms => new Promise(r => setTimeout(r, ms));
const PATIENCE = process.env.CI ? 3 : 1;
const TOKEN = 'b'.repeat(48);
const exe = process.platform === 'win32' ? 'easy-mcp.exe' : 'easy-mcp';
const REBOUND = process.argv[2] || path.join(__dirname, 'rust', 'target', 'release', exe);
const BROWSER = [
  process.env.REBOUND_QA_BROWSER,
  'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe',
  'C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe',
  'C:\\Program Files\\BraveSoftware\\Brave-Browser\\Application\\brave.exe',
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  '/usr/bin/google-chrome', '/usr/bin/google-chrome-stable', '/usr/bin/chromium', '/usr/bin/chromium-browser',
].find(p => p && fs.existsSync(p));

const freePort = () => new Promise(resolve => {
  const srv = net.createServer().listen(0, '127.0.0.1', () => { const { port } = srv.address(); srv.close(() => resolve(port)); });
});

async function waitFor(fn, what, timeoutMs = 8000) {
  const end = Date.now() + timeoutMs * PATIENCE;
  let last;
  while (Date.now() < end) {
    last = await fn();
    if (last) return last;
    await sleep(100);
  }
  throw new Error(`${what}: not seen in ${timeoutMs * PATIENCE} ms (last: ${JSON.stringify(last)})`);
}

function killTree(child) {
  if (!child || !child.pid) return;
  if (process.platform === 'win32') spawnSync('taskkill', ['/F', '/T', '/PID', String(child.pid)], { windowsHide: true });
  else child.kill('SIGKILL');
}

async function openBrowser(profile, size, zoom, more = []) {
  const port = await freePort();
  if (zoom) {
    fs.mkdirSync(path.join(profile, 'Default'), { recursive: true });
    fs.writeFileSync(path.join(profile, 'Default', 'Preferences'), JSON.stringify({ partition: { default_zoom_level: { x: Math.log(zoom) / Math.log(1.2) } } }));
  }
  const child = spawn(BROWSER, [
    '--headless=new', '--no-first-run', '--no-default-browser-check', '--disable-gpu', `--window-size=${size}`,
    ...(process.env.CI ? ['--no-sandbox'] : []),
    `--remote-debugging-port=${port}`, `--user-data-dir=${profile}`, ...more, 'about:blank',
  ], { windowsHide: true, stdio: 'ignore' });
  const version = await waitFor(() => fetch(`http://127.0.0.1:${port}/json/version`).then(r => r.json()).catch(() => null), 'browser', 20000);
  const ws = new WebSocket(version.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });
  let id = 0;
  const pending = new Map();
  const listeners = [];
  ws.onmessage = msg => {
    const d = JSON.parse(msg.data);
    if (!d.id) { listeners.forEach(fn => fn(d)); return; }
    const p = pending.get(d.id);
    pending.delete(d.id);
    if (p) d.error ? p.reject(new Error(d.error.message)) : p.resolve(d.result);
  };
  const send = (method, params = {}, sessionId) => new Promise((resolve, reject) => {
    const n = ++id;
    pending.set(n, { resolve, reject });
    ws.send(JSON.stringify({ id: n, method, params, sessionId }));
    setTimeout(() => { if (pending.delete(n)) reject(new Error(`timeout: ${method}`)); }, 15000 * PATIENCE);
  });
  const attach = async targetId => {
    const { sessionId } = await send('Target.attachToTarget', { targetId, flatten: true });
    const on = (method, params) => send(method, params, sessionId);
    const evaluate = async expression => {
      const r = await on('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true });
      if (r.exceptionDetails) throw new Error(`${expression.slice(0, 80)}: ${r.exceptionDetails.exception?.description || r.exceptionDetails.text}`);
      return r.result.value;
    };
    return { targetId, sessionId, send: on, evaluate };
  };
  const open = async url => attach((await send('Target.createTarget', { url, background: true })).targetId);
  return { child, port, wsPath: new URL(version.webSocketDebuggerUrl).pathname, send, attach, open, listen: fn => listeners.push(fn), version: version.Browser };
}

// The browser of every day answers no plain request on its debugging port and asks its owner at each connection
// (chrome://inspect/#remote-debugging): rebound-mcp then goes through its separate `browser-link` process.
// Headless cannot do that, so a small gate stands in front of it. rebound-mcp checks that the port belongs to Chrome:
// the gate runs under that name.
function gate(realPort) {
  const net = require('net');
  const srv = net.createServer(client => {
    client.on('error', () => {});
    client.once('data', first => {
      if (!/upgrade: *websocket/i.test(first)) { client.end('HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n'); return; }
      console.log('asked');
      const real = net.connect(realPort, '127.0.0.1');
      real.on('error', () => client.destroy());
      real.write(String(first).replaceAll(String(srv.address().port), String(realPort)));
      client.pipe(real).pipe(client);
    });
  }).listen(0, '127.0.0.1', () => console.log(`port ${srv.address().port}`));
}
async function asEverydayBrowser(browser, root, home) {
  const named = path.join(root, 'chrome.exe');
  fs.copyFileSync(process.execPath, named);
  const child = spawn(named, ['-e', `(${gate})(${browser.port})`], { windowsHide: true });
  let out = '';
  child.stdout.on('data', d => { out += d; });
  const [, port] = await waitFor(() => out.match(/port (\d+)/), 'gate of the everyday browser');
  const profile = path.join(home, 'Google', 'Chrome', 'User Data');
  fs.mkdirSync(profile, { recursive: true });
  fs.writeFileSync(path.join(profile, 'DevToolsActivePort'), `${port}\n${browser.wsPath}`);
  fs.writeFileSync(path.join(profile, 'Local State'), JSON.stringify({ profile: { info_cache: { 'Profile 6': { name: 'Work', user_name: 'boss@mail.test' } } } }));
  return { child, port: Number(port), asked: () => out.split('asked').length - 1 };
}

const PAGE = name => `<!doctype html><title>Page ${name} - Google Gemini</title>
<style>body{margin:0;font:16px sans-serif;height:3000px}input,button,a{position:absolute;left:40px;width:300px;height:40px}</style>
<input id="field" style="top:40px"><button id="ask" style="top:120px" onclick="window.answer=confirm('Really?')">Ask</button>
<a id="next" href="/next" style="top:200px">Next page</a>
<button aria-label="Google Account: Jo Doe (jo@mail.test)" style="top:280px">Jo</button>
<script>window.log=[];addEventListener('visibilitychange',()=>log.push(document.visibilityState));
addEventListener('click',e=>log.push('click '+e.isTrusted));addEventListener('blur',()=>log.push('blur'));</script>`;

async function main() {
  if (!BROWSER) { console.log('SKIP no Chrome, Edge or Brave on this machine: the Browser tab was NOT tested.'); return; }
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'rebound-view-'));
  const home = path.join(root, 'home');
  const proj = path.join(root, 'shop');
  fs.mkdirSync(home);
  fs.mkdirSync(proj);
  const running = [];
  let failures = 0;
  const check = (name, ok, detail) => {
    if (!ok) failures++;
    console.log(`${ok ? 'OK  ' : 'FAIL'} ${name}${ok ? '' : ` -- ${JSON.stringify(detail)}`}`);
  };
  const site = http.createServer((req, res) => {
    res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
    res.end(PAGE(req.url.slice(1)));
  });
  await new Promise(r => site.listen(0, '127.0.0.1', r));
  try {
    const env = {
      ...process.env, HOME: home, USERPROFILE: home, LOCALAPPDATA: home, XDG_DATA_HOME: home, XDG_CONFIG_HOME: home,
      EASY_MCP_TUNNEL: 'none', EASY_MCP_NO_TS_BOUNCE: '1', EASY_MCP_NO_UPDATE_CHECK: '1', EASY_MCP_NO_OS_NOTIFY: '1', EASY_MCP_NO_EXT_DEV_SYNC: '1',
    };
    delete env.REBOUND_MCP_HOME;
    delete env.EASY_MCP_HOME;
    const ui = spawn(REBOUND, ['ui', '--no-browser'], { cwd: root, env, windowsHide: true });
    running.push(ui);
    let out = '';
    ui.stdout.on('data', d => { out += d; });
    ui.stderr.on('data', d => { out += d; });
    const [, uiPort, token] = await waitFor(() => out.match(/127\.0\.0\.1:(\d+)\/\?t=([0-9a-f]+)/), 'rebound-mcp UI server', 15000);
    // A project, and the chat of one of the pages below at work in it.
    const projPort = await freePort();
    running.push(spawn(REBOUND, ['serve', proj, '--port', String(projPort), '--no-tunnel', '--no-open'], { cwd: root, env: { ...env, EASY_MCP_TOKEN: TOKEN }, windowsHide: true, stdio: 'ignore' }));
    await waitFor(() => fetch(`http://127.0.0.1:${projPort}/`).then(() => true, () => false), 'project server', 15000);
    const mcp = async (method, params, sid) => {
      const r = await fetch(`http://127.0.0.1:${projPort}/mcp/${TOKEN}`, {
        method: 'POST', headers: { 'Content-Type': 'application/json', Accept: 'application/json, text/event-stream', ...(sid ? { 'mcp-session-id': sid } : {}) },
        body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }),
      });
      await r.text();
      return r.headers.get('mcp-session-id');
    };
    const sid = await mcp('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'Gemini Web', version: '1' } });
    await mcp('tools/call', { name: 'write_file', arguments: { path: 'a.txt', content: 'hello', conversation: 'Page behind' } }, sid);

    const api = (route, body) => fetch(`http://127.0.0.1:${uiPort}/api/${route}`, {
      method: body ? 'POST' : 'GET', headers: { 'X-Token': token, 'Content-Type': 'application/json' }, body: body && JSON.stringify(body),
    }).then(r => r.json());

    const [everyday, screen] = await Promise.all([
      openBrowser(path.join(root, 'everyday'), '1100,760', 1.25, ['--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1']), openBrowser(path.join(root, 'screen'), '1400,860'),
    ]);
    running.push(everyday.child, screen.child);
    console.log(everyday.version);

    // The rebound-mcp window, before any browser is linked.
    const win = await screen.attach((await screen.send('Target.getTargets')).targetInfos.find(t => t.type === 'page').targetId);
    const problems = [];
    screen.listen(d => {
      if (d.method === 'Runtime.exceptionThrown') problems.push(d.params.exceptionDetails.exception?.description || d.params.exceptionDetails.text);
      if (d.method === 'Log.entryAdded' && d.params.entry.level === 'error') problems.push(`${d.params.entry.text} ${d.params.entry.url || ''}`);
      if (d.method === 'Runtime.consoleAPICalled' && d.params.type === 'error') problems.push(JSON.stringify(d.params.args.map(a => a.value || a.description)));
    });
    for (const domain of ['Page', 'Runtime', 'Log']) await win.send(`${domain}.enable`);
    const shot = async name => {
      if (!process.env.REBOUND_QA_SHOTS) return;
      const { data } = await win.send('Page.captureScreenshot', { format: 'jpeg', quality: 70 });
      fs.writeFileSync(path.join(process.env.REBOUND_QA_SHOTS, `${name}.jpg`), Buffer.from(data, 'base64'));
    };
    const key = async (k, code, keyCode, modifiers = 0, text) => {
      await win.send('Input.dispatchKeyEvent', { type: text ? 'keyDown' : 'rawKeyDown', key: k, code, windowsVirtualKeyCode: keyCode, modifiers, text });
      await win.send('Input.dispatchKeyEvent', { type: 'keyUp', key: k, code, windowsVirtualKeyCode: keyCode, modifiers });
    };
    await win.send('Page.navigate', { url: `http://127.0.0.1:${uiPort}/?t=${token}&lang=fr` });
    await waitFor(() => win.evaluate(`document.readyState === 'complete' && typeof ouvrirOnglet === 'function' && Object.keys(TEXTES.en || {}).length > 0`).catch(() => false), 'rebound-mcp window', 15000);
    // First start: the welcome window comes by itself, a moment later. Closed as a person closes it.
    await waitFor(() => win.evaluate(`!document.querySelector('#modal-guide').hidden`), 'welcome window');
    await key('Escape', 'Escape', 27);
    await waitFor(() => win.evaluate(`document.querySelector('#modal-guide').hidden`), 'welcome window closed');
    await key('5', 'Digit5', 53, 1);
    check('Alt+5 opens the Browser tab', await waitFor(() => win.evaluate(`!document.querySelector('#panneau-navigateur').hidden && !document.querySelector('#nav-message').hidden`), 'panel').catch(() => false));
    check('with no browser linked, the tab says so and how to link one', await win.evaluate(`!document.querySelector('#nav-integrer').hidden && document.querySelector('#nav-message-titre').textContent.length > 5`));
    await shot('1-empty');

    // Everyday browser: two chats where rebound-mcp comes in, one in front and one behind, and a page of another site.
    // No network: every https page is answered here.
    everyday.listen(d => {
      const quiet = (method, params, sid) => everyday.send(method, params, sid).catch(() => {});
      if (d.method === 'Target.attachedToTarget' && d.params.waitingForDebugger) {
        quiet('Fetch.enable', { patterns: [{ urlPattern: 'https://*' }] }, d.params.sessionId);
        quiet('Runtime.runIfWaitingForDebugger', {}, d.params.sessionId);
        // Its first request left before this: asked again, now that it is answered here.
        const { url } = d.params.targetInfo;
        if (url.startsWith('https://')) sleep(500).then(() => quiet('Page.navigate', { url }, d.params.sessionId));
      }
      if (d.method === 'Fetch.requestPaused') {
        quiet('Fetch.fulfillRequest', {
          requestId: d.params.requestId, responseCode: 200, responseHeaders: [{ name: 'Content-Type', value: 'text/html; charset=utf-8' }],
          body: Buffer.from(PAGE(new URL(d.params.request.url).pathname.slice(1))).toString('base64'),
        }, d.sessionId);
      }
    });
    await everyday.send('Target.setAutoAttach', { autoAttach: true, waitForDebuggerOnStart: true, flatten: true });
    const base = 'https://gemini.google.com';
    const other = await everyday.open(`http://127.0.0.1:${site.address().port}/private`);
    const [front, behind] = [await everyday.open('about:blank'), await everyday.open('about:blank')];
    await Promise.all([front.send('Page.navigate', { url: `${base}/front` }), behind.send('Page.navigate', { url: `${base}/behind` })]);
    for (const page of [front, behind]) await waitFor(() => page.evaluate(`document.title.startsWith('Page ') && document.readyState === 'complete'`).catch(() => false), 'chat page');
    await everyday.send('Target.activateTarget', { targetId: front.targetId });
    const guarded = process.platform === 'win32' ? await asEverydayBrowser(everyday, root, home) : null;
    if (guarded) running.push(guarded.child);
    const port = guarded ? guarded.port : everyday.port;
    const linked = await api('action', { nom: 'aistudio-connect', autoOpen: false, persistent: false, ...(guarded ? { browser: 'chrome' } : { cdpPort: port }) });
    check('the open browser is linked', linked.ok === true, linked.error);

    check('the everyday browser is zoomed, as many people have it', (await front.evaluate('devicePixelRatio')) === 1.25, await front.evaluate('devicePixelRatio'));

    const frames = () => win.evaluate(`Number(document.querySelector('#nav-ecran').dataset.frames || 0)`);
    const choose = async target => {
      await waitFor(() => win.evaluate(`(() => { const b = document.querySelector('[data-tab="${target}"]'); b?.click(); return Boolean(b); })()`), 'tab in the list', 10000);
      const had = await frames();
      await waitFor(async () => (await frames()) > had || null, 'picture', 8000).catch(() => null);
      await waitFor(() => win.evaluate(`!document.querySelector('#nav-ecran').hidden`), 'picture of the tab', 8000);
      await sleep(300);
    };
    // A point of the page, as a point of the rebound-mcp window.
    const at = async (x, y, page = front) => {
      const view = await page.evaluate('({ w: innerWidth, h: innerHeight })');
      const r = await win.evaluate(`(() => { const r = document.querySelector('#nav-ecran').getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height }; })()`);
      return { x: r.x + x / view.w * r.w, y: r.y + y / view.h * r.h };
    };
    const click = async (x, y, page) => {
      const p = await at(x, y, page);
      for (const type of ['mouseMoved', 'mousePressed', 'mouseReleased']) {
        await win.send('Input.dispatchMouseEvent', { type, ...p, button: type === 'mouseMoved' ? 'none' : 'left', buttons: type === 'mousePressed' ? 1 : 0, clickCount: 1 });
      }
    };
    const type = async text => {
      for (const c of text) await key(c, '', c.toUpperCase().charCodeAt(0) & 255, 0, c);
    };

    // Nothing is seen before the user chose a tab.
    await waitFor(() => win.evaluate(`Boolean(document.querySelector('[data-tab="${front.targetId}"]'))`), 'list of tabs', 12000);
    await sleep(1500);
    check('no tab is shown before one is chosen, and the list is open to choose from', await win.evaluate(`document.querySelector('#nav-ecran').hidden && !document.querySelector('#nav-message').hidden && !document.querySelector('.nav-active')`));
    const listed = () => win.evaluate(`[...document.querySelectorAll('.nav-onglet')].map(e => e.dataset.tab)`);
    const both = async () => { const l = await listed(); return l.length === 2 && l.includes(front.targetId) && l.includes(behind.targetId) && l; };
    check('the list holds the tabs where rebound-mcp is, and no other', Boolean(await waitFor(both, 'both chats').catch(() => false)), [await listed(), other.targetId]);
    check('nothing of another site leaves the server', !JSON.stringify(await api('browser/tabs')).includes('private'));
    const row = await waitFor(() => win.evaluate(`(() => { const r = document.querySelector('[data-tab="${behind.targetId}"]'); return r.querySelector('.nav-onglet-agent') && r.innerText; })()`), 'agent of the tab').catch(e => e.message);
    check('a tab says its chat, its site, its account, and who works from it in which project', /Page behind/.test(row) && /Gemini · jo@mail\.test/.test(row) && /shop · /.test(row), row);
    check('the tab of nobody says nothing of an agent', !(await win.evaluate(`document.querySelector('[data-tab="${front.targetId}"]').innerText`)).includes('shop'));
    if (guarded) check('the list names the browser profile and its account', /Work/.test(await win.evaluate(`document.querySelector('.nav-profil').innerText`)) && /boss@mail\.test/.test(await win.evaluate(`document.querySelector('.nav-profil').innerText`)), await win.evaluate(`document.querySelector('.nav-liste').innerText`));
    await shot('1-choose');
    const browserId = `cdp:${port}`;
    const live = tab => fetch(`http://127.0.0.1:${uiPort}/api/browser/live?browser=${browserId}&tab=${tab}`, { headers: { 'X-Token': token } }).then(r => r.headers.get('content-type').includes('json') ? r.json() : { ok: true });
    const refusedAct = await api('browser/act', { browser: browserId, tab: front.targetId, op: 'close' });
    const refusedLive = await live(front.targetId);
    check('a tab that was not chosen is neither filmed nor used', /not shown/.test(refusedLive.error) && /not shown/.test(refusedAct.error), [refusedLive, refusedAct]);

    const outside = [await api('browser/act', { browser: browserId, tab: other.targetId, op: 'show' }), await live(other.targetId)];
    check('a tab without rebound-mcp cannot be shown, even when asked for', outside.every(r => r.ok === false), outside);

    // Chosen from the page itself, by the button of the rebound-mcp panel.
    const inPanel = text => `(() => { const all = root => [...root.querySelectorAll('*')].flatMap(e => [e, ...(e.shadowRoot ? all(e.shadowRoot) : [])]); return all(document).filter(e => e.tagName === 'BUTTON' && e.textContent.includes(${JSON.stringify(text)})); })()`;
    await waitFor(() => behind.evaluate(`(() => { const b = ${inPanel('Show in Rebound')}[0]; if (!b) document.querySelectorAll('*').forEach(e => e.shadowRoot?.querySelector('.pill')?.click()); if (b) b.click(); return Boolean(b); })()`), 'button in the page', 15000);
    await waitFor(() => win.evaluate(`document.querySelector('#nav-ecran').dataset.frames > 0`), 'first picture', 12000);
    check('a tab switched on in its page comes up in rebound-mcp', (await win.evaluate(`document.querySelector('.nav-onglet[aria-current=true]').dataset.tab`)) === behind.targetId);
    check('the button in the page says it is shown', await waitFor(() => behind.evaluate(`${inPanel('Shown in Rebound')}.length > 0`), 'state of the button').catch(() => false));
    check('only that tab is shown, the other stays in the list', await win.evaluate(`document.querySelectorAll('.nav-active').length === 1 && document.querySelectorAll('.nav-onglet').length === 2`));
    const who = await win.evaluate(`document.querySelector('#nav-qui').innerText`);
    check('above the picture: profile, site, account, project', /Gemini/.test(who) && /jo@mail\.test/.test(who) && /shop/.test(who) && (!guarded || /Work/.test(who)), who);
    await sleep(400);
    await click(60, 60, behind);
    await type('ab');
    check('a tab that is behind is seen and used without coming to the front', await waitFor(() => behind.evaluate(`document.querySelector('#field').value === 'ab'`), 'text').catch(() => false), await behind.evaluate(`document.querySelector('#field').value`));
    const seen = await front.evaluate(`[document.visibilityState, log.join()]`);
    check('the tab in front stayed in front, untouched', seen[0] === 'visible' && !seen[1].includes('hidden') && !seen[1].includes('click'), seen);

    await choose(front.targetId);
    await click(60, 60);
    await type('niño €');
    await key('Backspace', 'Backspace', 8);
    await win.send('Input.insertText', { text: 'ñ' });
    const field = await waitFor(() => front.evaluate(`document.querySelector('#field').value === 'niño ñ' && 'niño ñ'`), 'text').catch(() => false);
    check('clicks and keys reach the page, accents included', field === 'niño ñ', await front.evaluate(`document.querySelector('#field').value`));
    check('the page takes the click for a real one', await front.evaluate(`log.includes('click true')`));
    await shot('2-page');

    const wheelAt = await at(500, 300);
    await win.send('Input.dispatchMouseEvent', { type: 'mouseWheel', ...wheelAt, deltaX: 0, deltaY: 400 });
    check('the wheel scrolls the page', await waitFor(() => front.evaluate('scrollY > 100'), 'scroll').catch(() => false));
    await front.evaluate('scrollTo(0, 0)');
    await sleep(300);

    await click(60, 140);
    check('a question of the page is shown', await waitFor(() => win.evaluate(`!document.querySelector('#nav-dialogue').hidden && document.querySelector('#nav-dialogue-texte').textContent === 'Really?'`), 'dialog').catch(() => false));
    await shot('3-question');
    await win.evaluate(`document.querySelector('#nav-dialogue-ok').click()`);
    check('and answered', await waitFor(() => front.evaluate('window.answer === true').catch(() => false), 'answer').catch(() => false));

    await click(60, 220);
    await waitFor(() => win.evaluate(`document.querySelector('#nav-adresse').value.endsWith('/next')`), 'address after a link').catch(() => false);
    check('a link followed in the picture changes the address', (await front.evaluate('location.pathname')) === '/next' && await win.evaluate(`document.querySelector('#nav-adresse').value.endsWith('/next')`));
    await win.evaluate(`document.querySelector('#nav-precedent').click()`);
    check('Back goes back', await waitFor(() => front.evaluate(`location.pathname === '/front'`).catch(() => false), 'back').catch(() => false));
    await win.evaluate(`(() => { const a = document.querySelector('#nav-adresse'); a.focus(); a.value = '${base.slice(8)}/typed'; document.querySelector('#nav-barre').requestSubmit(); })()`);
    check('an address typed is opened', await waitFor(() => front.evaluate(`location.pathname === '/typed'`).catch(() => false), 'address').catch(() => false));

    // Leaving the tab stops the picture, coming back starts it again.
    await win.evaluate(`document.querySelector('#nav-clavier').focus()`);
    await key('1', 'Digit1', 49, 1);
    check('Alt+1 leaves the page for another tab of rebound-mcp', await win.evaluate(`document.querySelector('#panneau-navigateur').hidden`));
    await sleep(500);
    const stopped = await frames();
    await front.evaluate(`setInterval(() => { document.body.style.background = '#' + Math.random().toString(16).slice(2, 8); }, 50); 0`);
    await sleep(900);
    check('nothing is filmed while the tab is not shown', (await frames()) === stopped, [stopped, await frames()]);
    await key('5', 'Digit5', 53, 1);
    check('coming back shows the page again', await waitFor(async () => (await frames()) > stopped + 5, 'picture').catch(() => false));

    await win.send('Emulation.setDeviceMetricsOverride', { width: 420, height: 800, deviceScaleFactor: 1, mobile: false });
    await sleep(700);
    const narrow = await win.evaluate(`(() => { const s = document.querySelector('#nav-scene').getBoundingClientRect(); return { right: s.right, height: s.height, page: document.documentElement.scrollWidth }; })()`);
    check('on a narrow window the page keeps its room and nothing sticks out', narrow.right <= 420 && narrow.height > 250 && narrow.page <= 420, narrow);
    await shot('4-narrow');
    await win.send('Emulation.clearDeviceMetricsOverride');

    const count = async () => (await everyday.send('Target.getTargets')).targetInfos.filter(t => t.type === 'page').length;
    const had = await count();
    await win.evaluate(`document.querySelector('.nav-navigateur-tete button').click()`);
    const offered = await win.evaluate(`[...document.querySelectorAll('.nav-sites button')].map(b => b.textContent).join()`);
    check('+ offers the sites where rebound-mcp comes in', offered === 'Gemini,Claude,AI Studio,DeepSeek,Qwen', offered);
    await shot('5-sites');
    await win.evaluate(`[...document.querySelectorAll('.nav-sites button')].find(b => b.textContent === 'Claude').click()`);
    check('+ opens one tab, and only one', await waitFor(async () => (await count()) === had + 1, 'new tab').catch(() => false), [had, await count()]);
    check('a tab opened from here is shown at once', await waitFor(() => win.evaluate(`document.querySelectorAll('.nav-active').length === 3`), 'new tab shown').catch(() => false));
    await choose(behind.targetId);
    await win.evaluate(`document.querySelector('.nav-active:has([data-tab="${behind.targetId}"]) .nav-arreter').click()`);
    check('a tab no longer shown stays open in the browser', await waitFor(() => win.evaluate(`!document.querySelector('.nav-active [data-tab="${behind.targetId}"]')`), 'tab removed').catch(() => false)
      && (await count()) === had + 1 && /not shown/.test((await live(behind.targetId)).error));
    // The same choice made in the window of the extension, which only knows the address of the tab.
    const extToken = fs.readdirSync(root, { recursive: true }).find(f => path.basename(f) === 'ext-token');
    const fromExtension = (url, on) => fetch(`http://127.0.0.1:${uiPort}/api/ext/rpc`, {
      method: 'POST', headers: { 'Content-Type': 'application/json', 'X-Ext-Token': fs.readFileSync(path.join(root, extToken), 'utf8').trim() },
      body: JSON.stringify({ type: 'SHOW_IN_REBOUND', on, url, title: '', browser: 'Chrome' }),
    }).then(r => r.json());
    const byExtension = [await fromExtension(`${base}/behind`), await fromExtension(`${base}/behind`, true), await fromExtension(`http://127.0.0.1:${site.address().port}/private`, true)];
    check('the extension switches a tab on by its address, and says when it cannot', byExtension[0].shown === false && byExtension[1].shown === true && byExtension[2].ok === false, byExtension);
    // A chat that goes to another site is no longer shown, nor listed, until it comes back.
    await choose(front.targetId);
    await front.evaluate(`location.href = 'https://elsewhere.test/secret'; 0`);
    await waitFor(() => front.evaluate(`location.host === 'elsewhere.test'`).catch(() => false), 'page elsewhere');
    check('a tab that goes to another site leaves the list and the picture', await waitFor(() => win.evaluate(`!document.querySelector('[data-tab="${front.targetId}"]') && !document.querySelector('#nav-adresse').value.includes('elsewhere')`), 'tab gone').catch(() => false)
      && (await live(front.targetId)).ok === false && !JSON.stringify(await api('browser/tabs')).includes('elsewhere'));
    await front.evaluate(`location.href = '${base}/front'; 0`);
    await choose(front.targetId);
    check('and comes back with its site', await win.evaluate(`!document.querySelector('#nav-ecran').hidden`));
    await everyday.send('Target.closeTarget', { targetId: front.targetId });
    check('a tab closed in the browser leaves the list, another is shown', await waitFor(() => win.evaluate(`!document.querySelector('[data-tab="${front.targetId}"]') && !document.querySelector('#nav-ecran').hidden`), 'closed tab', 10000).catch(() => false));

    // The Studio says it too, for each agent whose tab is known.
    await win.evaluate(`ouvrirOnglet('studio')`);
    const card = await waitFor(() => win.evaluate(`document.querySelector('.sess-card-ou')?.textContent`), 'agent card', 20000).catch(e => e.message);
    check('the Studio says in which profile an agent works', card === (guarded ? 'Work' : 'jo@mail.test'), card);
    await shot('6-studio');

    if (guarded) check('the browser was asked for its permission once, for the whole visit', guarded.asked() === 1, guarded.asked());
    const refused = await Promise.all(['file:///C:/Windows/win.ini', 'chrome://settings', 'https://example.com/'].map(url => api('browser/act', { browser: `cdp:${port}`, tab: behind.targetId, op: 'open', url })));
    check('files of the computer, browser pages and other sites are refused', refused.every(r => r.ok === false), refused);
    const noToken = await fetch(`http://127.0.0.1:${uiPort}/api/browser/tabs`);
    check('without the token nothing is shown', noToken.status === 401 || noToken.status === 403, noToken.status);
    check('no error in the rebound-mcp window', problems.length === 0, problems.slice(0, 4));
  } finally {
    site.close();
    running.forEach(killTree);
    await sleep(800);
    try { fs.rmSync(root, { recursive: true, force: true, maxRetries: 8, retryDelay: 400 }); } catch { /* the system temp folder is cleaned anyway */ }
  }
  if (failures) throw new Error(`${failures} check(s) of the Browser tab failed`);
  console.log('All Browser tab checks passed');
}

module.exports = { BROWSER, REBOUND, sleep, waitFor, killTree, freePort, openBrowser };
if (require.main === module) main().then(() => process.exit(0), err => { console.error(`FAIL ${err.message}`); process.exit(1); });
