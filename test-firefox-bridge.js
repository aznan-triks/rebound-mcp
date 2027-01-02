// The Firefox extension in a real headless Firefox, against a throwaway rebound-mcp UI server.
// Reading the files is not enough: 3.63.0 to 3.67.1 shipped an extension that loaded fine and did nothing on three sites.
// Usage: node test-firefox-bridge.js [path to the rebound-mcp binary]. Skipped when Firefox is not installed.
'use strict';
const { spawn, spawnSync } = require('child_process');
const fs = require('fs');
const net = require('net');
const os = require('os');
const path = require('path');

const sleep = ms => new Promise(r => setTimeout(r, ms));
const PATIENCE = process.env.CI ? 3 : 1;

function findFirefox() {
  const fixed = [
    process.env.FIREFOX_BIN,
    'C:\\Program Files\\Mozilla Firefox\\firefox.exe',
    'C:\\Program Files (x86)\\Mozilla Firefox\\firefox.exe',
    '/Applications/Firefox.app/Contents/MacOS/firefox',
    '/usr/bin/firefox',
  ].filter(Boolean);
  return fixed.find(p => fs.existsSync(p)) || '';
}

function findRebound() {
  const exe = process.platform === 'win32' ? 'easy-mcp.exe' : 'easy-mcp';
  return process.argv[2] || path.join(__dirname, 'rust', 'target', 'release', exe);
}

const freePort = () => new Promise(resolve => {
  const srv = net.createServer().listen(0, '127.0.0.1', () => {
    const { port } = srv.address();
    srv.close(() => resolve(port));
  });
});

async function waitFor(fn, what, timeoutMs) {
  const end = Date.now() + timeoutMs * PATIENCE;
  let last = null;
  while (Date.now() < end) {
    last = await fn();
    if (last && last.done) return last.value;
    await sleep(150);
  }
  throw new Error(`${what}: not seen in ${timeoutMs * PATIENCE} ms (last: ${JSON.stringify(last && last.value)})`);
}

function killTree(child) {
  if (!child || !child.pid) return;
  if (process.platform === 'win32') spawnSync('taskkill', ['/F', '/T', '/PID', String(child.pid)], { windowsHide: true });
  else child.kill('SIGKILL');
}

// WebDriver BiDi: Firefox dropped the Chrome protocol.
async function openBidi(port) {
  const ws = await waitFor(() => new Promise(resolve => {
    const sock = new WebSocket(`ws://127.0.0.1:${port}/session`);
    sock.onopen = () => resolve({ done: true, value: sock });
    sock.onerror = () => resolve({ done: false, value: 'refused' });
  }), 'Firefox remote port', 30000);
  let id = 0;
  const pending = new Map();
  const handlers = new Map();
  ws.onmessage = msg => {
    const data = JSON.parse(msg.data);
    if (data.id) {
      const waiting = pending.get(data.id);
      pending.delete(data.id);
      if (!waiting) return;
      if (data.type === 'error') waiting.reject(new Error(`${data.error}: ${data.message}`));
      else waiting.resolve(data.result);
    } else if (handlers.has(data.method)) {
      handlers.get(data.method)(data.params);
    }
  };
  return {
    on: (method, fn) => handlers.set(method, fn),
    send: (method, params = {}) => new Promise((resolve, reject) => {
      const n = ++id;
      pending.set(n, { resolve, reject });
      ws.send(JSON.stringify({ id: n, method, params }));
      setTimeout(() => { if (pending.delete(n)) reject(new Error(`timeout: ${method}`)); }, 20000 * PATIENCE);
    }),
  };
}

// Every site gets a blank local page: no account, no network.
const SITES = [
  ['https://aistudio.google.com/prompts/new_chat', 'rebound-aistudio-host'],
  ['https://gemini.google.com/app', 'rebound-autocontinue-host'],
  ['https://claude.ai/new', 'rebound-autocontinue-host'],
  ['https://chat.deepseek.com/', 'rebound-chat-agent-dom-style'],
  ['https://chat.qwen.ai/', 'rebound-chat-agent-dom-style'],
];

async function main() {
  const firefox = findFirefox();
  if (!firefox) {
    console.log('SKIP Firefox is not installed on this machine: the Firefox extension was NOT tested.');
    return;
  }
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'rebound-firefox-'));
  const home = path.join(root, 'home');
  const profile = path.join(root, 'profile');
  fs.mkdirSync(home);
  fs.mkdirSync(profile);
  let ui = null;
  let ff = null;
  let failures = 0;
  const check = (name, ok, detail) => {
    if (!ok) failures++;
    console.log(`${ok ? 'OK  ' : 'FAIL'} ${name}${ok ? '' : ` -- ${JSON.stringify(detail)}`}`);
  };
  try {
    const env = {
      ...process.env,
      HOME: home,
      USERPROFILE: home,
      LOCALAPPDATA: home,
      XDG_DATA_HOME: home,
      XDG_CONFIG_HOME: home,
      EASY_MCP_TUNNEL: 'none',
      EASY_MCP_NO_TS_BOUNCE: '1',
      EASY_MCP_NO_UPDATE_CHECK: '1',
      EASY_MCP_NO_OS_NOTIFY: '1',
      EASY_MCP_NO_EXT_DEV_SYNC: '1',
    };
    delete env.REBOUND_MCP_HOME;
    delete env.EASY_MCP_HOME;
    // No port given, as people start it: the port must still be the same the next time.
    const startUi = async () => {
      ui = spawn(findRebound(), ['ui', '--no-browser'], { cwd: root, env, windowsHide: true });
      let out = '';
      ui.stdout.on('data', d => { out += d; });
      ui.stderr.on('data', d => { out += d; });
      return waitFor(() => {
        const m = out.match(/127\.0\.0\.1:(\d+)\/\?t=([0-9a-f]+)/);
        return { done: Boolean(m), value: m ? { port: m[1], token: m[2] } : out.length };
      }, 'rebound-mcp UI server', 15000);
    };
    let server = await startUi();
    const askExtension = body => fetch(`http://127.0.0.1:${server.port}/api/aistudio/ext-command`, {
      method: 'POST',
      headers: { 'X-Token': server.token, 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
    }).then(r => r.json());

    const ffPort = await freePort();
    ff = spawn(firefox, ['-headless', '-no-remote', '-profile', profile, `--remote-debugging-port=${ffPort}`, 'about:blank'], { windowsHide: true, stdio: 'ignore' });
    const bidi = await openBidi(ffPort);
    const session = await bidi.send('session.new', { capabilities: {} });
    console.log(`Firefox ${session.capabilities.browserVersion}`);
    await bidi.send('session.subscribe', { events: ['network.beforeRequestSent'] });
    await bidi.send('network.addIntercept', {
      phases: ['beforeRequestSent'],
      urlPatterns: SITES.map(([url]) => ({ type: 'pattern', hostname: new URL(url).hostname })),
    });
    bidi.on('network.beforeRequestSent', p => {
      if (!p.isBlocked) return;
      bidi.send('network.provideResponse', {
        request: p.request.request,
        statusCode: 200,
        headers: [{ name: 'Content-Type', value: { type: 'string', value: 'text/html' } }],
        body: { type: 'string', value: '<!doctype html><title>test page</title><body><main><textarea></textarea></main></body>' },
      }).catch(() => {});
    });

    // The file people download, one single file: a Flatpak Firefox reads the file it is given, never its folder.
    const answer = await fetch(`http://127.0.0.1:${server.port}/api/extension/rebound-mcp-firefox.xpi?t=${server.token}`);
    const file = path.join(root, 'downloaded.xpi');
    fs.writeFileSync(file, Buffer.from(await answer.arrayBuffer()));
    check('the Firefox extension is offered as one file', answer.status === 200 && fs.statSync(file).size > 10000, answer.status);
    await bidi.send('webExtension.install', { extensionData: { type: 'archivePath', path: file } });
    const clients = await waitFor(async () => {
      const r = await askExtension({ probeOnly: true });
      return { done: r.connected === true, value: r.clients };
    }, 'extension connected to rebound-mcp', 10000);
    await sleep(1500);
    const settled = (await askExtension({ probeOnly: true })).clients;
    check('the extension connects to rebound-mcp as Firefox', clients.some(c => c.browser === 'Firefox'), clients);
    check('one Firefox is listed once, not with a ghost twin', settled.length === 1, settled.map(c => c.browser));

    const context = (await bidi.send('browsingContext.getTree')).contexts[0].context;
    for (const [url, marker] of SITES) {
      const host = new URL(url).hostname;
      await bidi.send('browsingContext.navigate', { context, url, wait: 'complete' });
      const seen = await waitFor(async () => {
        const r = await bidi.send('script.evaluate', {
          expression: `Boolean(document.getElementById(${JSON.stringify(marker)}))`,
          target: { context },
          awaitPromise: false,
        });
        return { done: r.result && r.result.value === true, value: r.result && r.result.value };
      }, marker, 6000).catch(e => e.message);
      check(`the bridge starts on ${host}`, seen === true, seen);
    }

    const listed = await askExtension({ command: { type: 'EXT_LIST_TABS' }, timeoutMs: 8000 });
    const tabs = (listed.result && listed.result.tabs) || [];
    check('rebound-mcp lists the Firefox tabs', tabs.some(t => t.url.startsWith('https://chat.qwen.ai/')), listed);

    const inside = await askExtension({ command: { type: 'EXT_LIST_TABS', supportedOnly: true, injectedOnly: true }, timeoutMs: 8000 });
    const insideTabs = (inside.result && inside.result.tabs) || [];
    check('and tells the ones where its script runs', insideTabs.length === 1 && insideTabs[0].url.startsWith('https://chat.qwen.ai/'), inside);
    await bidi.send('browsingContext.navigate', { context, url: 'about:blank', wait: 'complete' });
    const gone = await askExtension({ command: { type: 'EXT_LIST_TABS', supportedOnly: true, injectedOnly: true }, timeoutMs: 8000 });
    check('a tab without the script is not one of them', gone.result && gone.result.tabs.length === 0, gone);

    const before = server.port;
    killTree(ui);
    await sleep(500);
    server = await startUi();
    check('rebound-mcp starts again on the same port', server.port === before, [before, server.port]);
    const back = await waitFor(async () => {
      const r = await askExtension({ probeOnly: true });
      return { done: r.connected === true, value: r.clients };
    }, 'extension connected again', 40000).catch(e => e.message);
    check('the extension finds rebound-mcp again after a restart', Array.isArray(back), back);
  } finally {
    killTree(ff);
    killTree(ui);
    await sleep(800);
    try { fs.rmSync(root, { recursive: true, force: true, maxRetries: 8, retryDelay: 400 }); } catch { /* the system temp folder is cleaned anyway */ }
  }
  if (failures) throw new Error(`${failures} Firefox check(s) failed`);
  console.log('All Firefox checks passed');
}

main().then(() => process.exit(0), err => {
  console.error(`FAIL ${err.message}`);
  process.exit(1);
});
