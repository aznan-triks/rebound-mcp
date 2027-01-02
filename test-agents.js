// Several chats working on ONE project at the same time, as the web sites really do it: a new MCP session for
// almost every call, calls interleaved. The Studio must show one section per chat, each with its own files,
// commands and name. Real server, real window, real browser.
// Usage: node test-agents.js [path to the rebound-mcp binary]. REBOUND_QA_SHOTS=<folder> keeps pictures.
'use strict';
const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { BROWSER, REBOUND, sleep, waitFor, killTree, freePort, openBrowser } = require('./test-browser-view.js');

const TOKEN = 'a'.repeat(48);

async function main() {
  if (!BROWSER) { console.log('SKIP no Chrome, Edge or Brave on this machine: the agents of Studio were NOT tested.'); return; }
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'rebound-agents-'));
  const home = path.join(root, 'home');
  const proj = path.join(root, 'shop');
  fs.mkdirSync(home);
  fs.mkdirSync(proj);
  for (const f of ['menu.css', 'server.js', 'notes.md']) fs.writeFileSync(path.join(proj, f), `first line of ${f}\nsecond line\n`);
  const running = [];
  let failures = 0;
  const check = (name, ok, detail) => {
    if (!ok) failures++;
    console.log(`${ok ? 'OK  ' : 'FAIL'} ${name}${ok ? '' : ` -- ${JSON.stringify(detail)}`}`);
  };
  try {
    const env = {
      ...process.env, HOME: home, USERPROFILE: home, LOCALAPPDATA: home, XDG_DATA_HOME: home, XDG_CONFIG_HOME: home, EASY_MCP_TOKEN: TOKEN,
      EASY_MCP_TUNNEL: 'none', EASY_MCP_NO_TS_BOUNCE: '1', EASY_MCP_NO_UPDATE_CHECK: '1', EASY_MCP_NO_OS_NOTIFY: '1', EASY_MCP_NO_EXT_DEV_SYNC: '1',
    };
    for (const k of ['REBOUND_MCP_HOME', 'EASY_MCP_HOME']) delete env[k];
    const port = await freePort();
    let out = '';
    for (const args of [['serve', proj, '--port', String(port), '--no-tunnel', '--no-open'], ['ui', '--no-browser']]) {
      const child = spawn(REBOUND, args, { cwd: root, env, windowsHide: true });
      running.push(child);
      child.stdout.on('data', d => { out += d; });
      child.stderr.on('data', d => { out += d; });
    }
    const url = `http://127.0.0.1:${port}/mcp/${TOKEN}`;
    await waitFor(() => fetch(`http://127.0.0.1:${port}/`).then(() => true, () => false), 'project server', 15000);
    const [, uiPort, token] = await waitFor(() => out.match(/127\.0\.0\.1:(\d+)\/\?t=([0-9a-f]+)/), 'rebound-mcp UI server', 15000);

    // One call through a brand new session, as Gemini does.
    const post = async (body, sid) => {
      const r = await fetch(url, {
        method: 'POST', headers: { 'Content-Type': 'application/json', Accept: 'application/json, text/event-stream', ...(sid ? { 'mcp-session-id': sid } : {}) },
        body: JSON.stringify({ jsonrpc: '2.0', id: 1, ...body }),
      });
      const raw = await r.text();
      return { sid: r.headers.get('mcp-session-id'), body: JSON.parse(raw.slice(raw.indexOf('{'), raw.lastIndexOf('}') + 1)) };
    };
    const open = async () => (await post({ method: 'initialize', params: { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'Gemini Web', version: '1' } } })).sid;
    const call = async (conversation, name, args) => {
      const r = await post({ method: 'tools/call', params: { name, arguments: conversation ? { ...args, conversation } : args } }, await open());
      return r.body.result;
    };
    const tools = (await post({ method: 'tools/list', params: {} }, await open())).body.result.tools;
    check('every tool asks which conversation is calling', tools.length > 20 && tools.every(t => t.inputSchema.required.includes('conversation')), tools.filter(t => !t.inputSchema.required?.includes('conversation')).map(t => t.name));

    const win = await (async () => {
      const screen = await openBrowser(path.join(root, 'screen'), '1500,900');
      running.push(screen.child);
      const page = await screen.attach((await screen.send('Target.getTargets')).targetInfos.find(t => t.type === 'page').targetId);
      page.problems = [];
      screen.listen(d => {
        if (d.method === 'Runtime.exceptionThrown') page.problems.push(d.params.exceptionDetails.exception?.description || d.params.exceptionDetails.text);
        if (d.method === 'Runtime.consoleAPICalled' && d.params.type === 'error') page.problems.push(JSON.stringify(d.params.args.map(a => a.value || a.description)));
      });
      for (const domain of ['Page', 'Runtime']) await page.send(`${domain}.enable`);
      return page;
    })();
    const shot = async name => {
      if (!process.env.REBOUND_QA_SHOTS) return;
      const { data } = await win.send('Page.captureScreenshot', { format: 'jpeg', quality: 70 });
      fs.writeFileSync(path.join(process.env.REBOUND_QA_SHOTS, `${name}.jpg`), Buffer.from(data, 'base64'));
    };
    // What a person reads in each section.
    const sections = () => win.evaluate(`[...document.querySelectorAll('#studio-multi-grid > .multi-tile')].map(el => ({
      name: el.querySelector('.multi-tile-nom').textContent, folder: el.querySelector('.multi-tile-port').textContent, color: el.style.getPropertyValue('--sess-c'),
      text: el.innerText, undoAll: !el.querySelector('.multi-undo-all-btn').hidden }))`);

    // Work already done before the window opens: it must be found again in the right section.
    await call('Menu mobile', 'edit_file', { path: 'menu.css', old_text: 'first line of menu.css', new_text: 'nav { color: teal }' });
    await call('Serveur', 'read_file', { path: 'server.js' });
    await win.send('Page.navigate', { url: `http://127.0.0.1:${uiPort}/?t=${token}&lang=fr` });
    await waitFor(() => win.evaluate(`document.readyState === 'complete' && typeof ouvrirOnglet === 'function' && Object.keys(TEXTES.en || {}).length > 0`).catch(() => false), 'rebound-mcp window', 15000);
    await waitFor(() => win.evaluate(`!document.querySelector('#modal-guide').hidden`), 'welcome window');
    await win.evaluate(`document.querySelector('#modal-guide').hidden = true; ouvrirOnglet('studio')`);
    check('the window starts without an error', win.problems.length === 0, win.problems.slice(0, 2));
    check('one project with two agents offers the Multi view', await waitFor(() => win.evaluate(`!document.querySelector('#studio-vue-switch').hidden && document.querySelector('#studio-multi-count').textContent === '2'`), 'Multi view', 12000).catch(() => false));
    await win.evaluate(`document.querySelector('#studio-vue-multi').click()`);
    const two = await waitFor(async () => { const s = await sections(); return s.length === 2 && s.every(x => /menu\.css|server\.js/.test(x.text)) && s; }, 'two sections').catch(sections);
    check('each section bears the name of its conversation, and the project', two.map(s => s.name).sort().join('|') === 'Gemini · Menu mobile|Gemini · Serveur' && two.every(s => s.folder === 'shop' && /shop/.test(s.text)), two);
    check('sections have different colours', new Set(two.map(s => s.color)).size === 2 && two.every(s => s.color), two.map(s => s.color));
    await shot('1-two');

    // Now everybody works at once.
    for (let i = 0; i < 4; i++) {
      await Promise.all([
        call('Menu mobile', 'edit_file', { path: 'menu.css', old_text: 'second line', new_text: `second line\n.item${i} { top: ${i}px }` }),
        call(i % 2 ? 'Serveur' : 'SERVEUR', 'write_file', { path: 'server.js', content: `listen(${i})\n` }),
        call('Relecture des notes', 'read_file', { path: 'notes.md' }),
      ]);
    }
    const own = { 'Gemini · Menu mobile': 'menu.css', 'Gemini · Serveur': 'server.js', 'Gemini · Relecture des notes': 'notes.md' };
    const three = await waitFor(async () => { const s = await sections(); return s.length === 3 && s.every(x => x.text.includes(own[x.name])) && /listen\(3\)/.test(s.find(x => x.name === 'Gemini · Serveur').text) && s; }, 'three sections', 12000).catch(sections);
    check('a third agent gets its own section while the others go on', three.length === 3, three.map(s => s.name));
    // The file tree belongs to the project: only the open files, feed and code tell who did what.
    const mine = await win.evaluate(`[...multiStates.values()].filter(s => s.agent).map(s => [nomAgentMulti(s.agent), [...s.files.keys()].join(), s.mcp.appels, s.feed.length])`);
    check('no section holds the work of another', mine.length === 3 && mine.every(([name, files]) => files === own[name]), mine);
    check('each section counts its own calls', mine.every(([name, , calls]) => calls === (name === 'Gemini · Relecture des notes' ? 4 : 5)), mine);
    check('"undo everything" of the project is not offered in the section of one agent', three.every(s => !s.undoAll), three.map(s => s.undoAll));
    const titles = await waitFor(async () => { const l = await win.evaluate(`[...document.querySelectorAll('.multi-tile')].map(el => [el.querySelector('.multi-tile-nom').textContent, el.querySelector('.multi-ed-title-wrap').innerText])`); return l.every(([name, title]) => title.includes(own[name])) && l; }, 'file names', 1500).catch(e => e.message);
    check('each section says which file is open while the agent writes', Array.isArray(titles), titles);
    await sleep(700);
    await shot('2-three');

    await call('', 'read_file', { path: 'notes.md' });
    await call('', 'read_file', { path: 'menu.css' });
    const four = await waitFor(async () => { const s = await sections(); return s.length === 4 && s; }, 'unnamed section', 12000).catch(sections);
    check('calls without a name share one section that says so', four.length === 4 && four.filter(s => /sans nom/.test(s.name)).length === 1, four.map(s => s.name));

    // Solo view of one agent, from its section.
    await win.evaluate(`[...document.querySelectorAll('.multi-tile')].find(el => /Serveur/.test(el.querySelector('.multi-tile-nom').textContent)).querySelector('.multi-focus-btn').click()`);
    const solo = await waitFor(() => win.evaluate(`!vueMultiActive && sessionFiltre && infoSession(sessionFiltre).label`), 'Solo view').catch(() => '');
    check('"Solo" of a section opens the view of that agent', solo === 'Gemini · Serveur', solo);
    await sleep(700);
    await shot('3-solo');
    const cards = await win.evaluate(`[...sessionMetaMap.values()].filter(m => m.title).map(m => [m.label, m.couleur])`);
    check('Solo names and colours each agent as Multi does', cards.length === 3 && cards.every(([label, color]) => own[label] && three.find(s => s.name === label).color === color), cards);
    check('no error in the rebound-mcp window', win.problems.length === 0, win.problems.slice(0, 4));
    if (failures) console.log(`window: ${JSON.stringify(win.problems.slice(0, 4))}`);
  } finally {
    running.forEach(killTree);
    await sleep(800);
    try { fs.rmSync(root, { recursive: true, force: true, maxRetries: 8, retryDelay: 400 }); } catch { /* the system temp folder is cleaned anyway */ }
  }
  if (failures) throw new Error(`${failures} check(s) of the agents failed`);
  console.log('All agent checks passed');
}

main().then(() => process.exit(0), err => { console.error(`FAIL ${err.message}`); process.exit(1); });
