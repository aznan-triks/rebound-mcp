// End-to-end integration & multi-agent stress test for the Rust `easy-mcp` binary.
const { spawn, spawnSync, execFileSync } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const http = require('http');
const net = require('net');

// Isolate spawned servers from host REBOUND_MCP_* / EASY_MCP_* env overrides
delete process.env.REBOUND_MCP_HOME;
delete process.env.EASY_MCP_HOME;
delete process.env.REBOUND_MCP_DEBUG;
delete process.env.EASY_MCP_DEBUG;

const LOCAL_BIN = path.join(__dirname, 'rust', 'target', 'release', process.platform === 'win32' ? 'easy-mcp.exe' : 'easy-mcp');
const BIN = process.env.EASY_MCP_BIN || (fs.existsSync(LOCAL_BIN) ? LOCAL_BIN : '/caches/target/release/easy-mcp');
const TOKEN = 'r'.repeat(48);
const freePort = () => new Promise((res, rej) => { const s = net.createServer(); s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => res(p)); }); s.on('error', rej); });
const killAndWait = (proc, timeoutMs = 3000, graceMs = 0) => new Promise(resolve => {
  if (!proc || proc.exitCode !== null || proc.signalCode !== null) return resolve();
  let killTimer = null;
  const done = () => { clearTimeout(t); if (killTimer) clearTimeout(killTimer); resolve(); };
  const t = setTimeout(done, timeoutMs);
  proc.once('close', done);
  proc.once('exit', done);
  const doKill = () => { try { proc.kill(); } catch { done(); } };
  if (graceMs > 0) killTimer = setTimeout(doKill, graceMs);
  else doKill();
});
const rmTemp = dir => {
  try { fs.rmSync(dir, { recursive: true, force: true, maxRetries: 15, retryDelay: 100 }); } catch {}
};
const proj = fs.mkdtempSync(path.join(os.tmpdir(), 'easymcp-rust-'));
const home = fs.mkdtempSync(path.join(os.tmpdir(), 'easymcp-rust-home-'));
fs.mkdirSync(path.join(proj, '.git'));
fs.writeFileSync(path.join(proj, 'hello.txt'), 'hello\n');
fs.writeFileSync(path.join(proj, '.env'), 'SECRET=topsecret\n');
fs.writeFileSync(path.join(proj, 'shared.txt'), 'line1: A\nline2: B\nline3: C\nline4: D\n');
fs.writeFileSync(path.join(proj, 'index.html'), '<h1>Rust Preview</h1>');

const res = [];
const ok = (name, cond, info = '') =>
  res.push((cond ? 'OK   ' : 'FAIL ') + ' ' + name + (cond ? '' : ' -> ' + String(info).slice(0, 300)));

let srv = null, log = '', PORT = 0, B = '';
let rpcId = 0;

async function rpc(method, params, sessionId = '', tok = TOKEN, extraHeaders = {}) {
  const headers = {
    'Content-Type': 'application/json',
    Accept: 'application/json, text/event-stream',
    ...(sessionId ? { 'Mcp-Session-Id': sessionId } : {}),
    ...extraHeaders,
  };
  const r = await fetch(`${B}/mcp/${tok}`, {
    method: 'POST',
    headers,
    body: JSON.stringify({ jsonrpc: '2.0', id: ++rpcId, method, params }),
  });
  const text = await r.text();
  const m = text.match(/\{[\s\S]*\}/);
  return {
    status: r.status,
    headers: r.headers,
    sessionId: r.headers.get('mcp-session-id'),
    raw: text,
    body: m ? JSON.parse(m[0]) : text,
  };
}

async function call(name, args, sessionId = '') {
  const r = await rpc('tools/call', { name, arguments: args }, sessionId);
  return r.body?.result?.content?.[0]?.text ?? JSON.stringify(r.body);
}

(async () => {
  PORT = await freePort();
  B = `http://127.0.0.1:${PORT}`;
  srv = spawn(BIN, ['serve', proj, '--port', String(PORT), '--no-tunnel', '--no-open'], {
    env: { ...process.env, EASY_MCP_TOKEN: TOKEN, HOME: home, USERPROFILE: home },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  srv.stdout.on('data', d => (log += d));
  srv.stderr.on('data', d => (log += d));
  const admPath = path.join(home, '.easy-mcp', `admin-${PORT}.json`);
  for (let i = 0; i < 100 && (!log.includes(String(PORT)) || !fs.existsSync(admPath)); i++) await new Promise(r => setTimeout(r, 40));
  const admInfo = JSON.parse(fs.readFileSync(admPath, 'utf8'));
  const admHdr = { 'X-Easy-Mcp-Admin': admInfo.admin };

  // 1. Security & hardening
  ok('bad token refused (401)', (await rpc('initialize', {}, '', 'x'.repeat(48))).status === 401);
  const badPct = await fetch(`${B}/mcp/%ZZ`);
  ok('malformed %ZZ returns 400 and server stays alive', badPct.status === 400 && srv.exitCode === null, badPct.status);
  const init1 = await rpc('initialize', { protocolVersion: '2025-11-25', clientInfo: { name: 'Agent1' } });
  const s1 = init1.sessionId;
  ok('initialize negotiates 2025-11-25 + session id', init1.status === 200 && init1.body.result.protocolVersion === '2025-11-25' && !!s1);

  // 1b. Public MCP server icon (default rebound-mcp logo + project icon / desktop.ini override + serverInfo.icons)
  const defaultIcoResp = await fetch(`${B}/favicon.ico`);
  const defaultIcoBuf = Buffer.from(await defaultIcoResp.arrayBuffer());
  const defaultPngResp = await fetch(`${B}/icon.png`);
  const defaultPngBuf = Buffer.from(await defaultPngResp.arrayBuffer());
  const relFavResp = await fetch(`${B}/mcp/favicon.ico`);
  const relTokPngResp = await fetch(`${B}/mcp/${TOKEN}/icon.png`);
  const tunRootResp = await fetch(`${B}/`, { headers: { 'X-Forwarded-For': '203.0.113.10' } });
  const tunRootHtml = await tunRootResp.text();
  const initIcons = init1.body?.result?.serverInfo?.icons || [];
  ok(
    'icons: public /favicon.ico, /icon.png, relative /mcp/.../icon & tunneled / icon stub work without auth and initialize includes serverInfo.icons',
    defaultIcoResp.status === 200 &&
      (defaultIcoResp.headers.get('content-type') || '').includes('image/x-icon') &&
      defaultIcoBuf.length > 100 &&
      defaultPngResp.status === 200 &&
      (defaultPngResp.headers.get('content-type') || '').includes('image/png') &&
      defaultPngBuf.subarray(0, 4).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47])) &&
      relFavResp.status === 200 &&
      relTokPngResp.status === 200 &&
      (relTokPngResp.headers.get('content-type') || '').includes('image/png') &&
      tunRootResp.status === 200 &&
      (tunRootResp.headers.get('content-type') || '').includes('text/html') &&
      tunRootHtml.includes('rel="icon"') &&
      Array.isArray(initIcons) &&
      initIcons.some(ic => typeof ic.src === 'string' && ic.src.startsWith('data:image/png;base64,')),
    JSON.stringify({ ico: defaultIcoResp.status, png: defaultPngResp.status, relFav: relFavResp.status, relTokPng: relTokPngResp.status, tunRoot: tunRootResp.status, initIconsCount: initIcons.length })
  );
  const customProjPng = Buffer.from('\x89PNG\r\n\x1a\ncustom-project-icon', 'binary');
  fs.writeFileSync(path.join(proj, 'favicon.png'), customProjPng);
  const projFavResp = await fetch(`${B}/favicon.ico`);
  const projFavBuf = Buffer.from(await projFavResp.arrayBuffer());
  const customSvg = Buffer.from('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"></svg>');
  fs.writeFileSync(path.join(proj, 'folder-icon.svg'), customSvg);
  fs.writeFileSync(path.join(proj, 'desktop.ini'), '[.ShellClassInfo]\r\nIconResource=folder-icon.svg,0\r\n');
  const iniFavResp = await fetch(`${B}/favicon.ico`);
  const iniFavBuf = Buffer.from(await iniFavResp.arrayBuffer());
  const initWithProjIcon = await rpc('initialize', { protocolVersion: '2025-11-25', clientInfo: { name: 'AgentIcon' } });
  const projInitIcons = initWithProjIcon.body?.result?.serverInfo?.icons || [];
  fs.rmSync(path.join(proj, 'desktop.ini'), { force: true });
  fs.rmSync(path.join(proj, 'folder-icon.svg'), { force: true });
  fs.rmSync(path.join(proj, 'favicon.png'), { force: true });
  ok(
    'icons: project favicon.png and Windows desktop.ini override default icon on /favicon.ico and serverInfo.icons',
    projFavResp.status === 200 &&
      projFavBuf.equals(customProjPng) &&
      iniFavResp.status === 200 &&
      (iniFavResp.headers.get('content-type') || '').includes('image/svg+xml') &&
      iniFavBuf.equals(customSvg) &&
      projInitIcons.some(ic => typeof ic.src === 'string' && ic.src.startsWith('data:image/svg+xml;base64,')),
    JSON.stringify({ projStatus: projFavResp.status, iniStatus: iniFavResp.status, projInitIcons })
  );
  ok('path escape blocked', /escapes/.test(await call('read_file', { path: '../etc/passwd' }, s1)));
  ok('.GIT/CONFIG blocked when shell off', /blocked/i.test(await call('write_file', { path: '.GIT/CONFIG', content: 'x' }, s1)));
  ok('.gitattributes blocked when shell off', /blocked/i.test(await call('write_file', { path: '.gitattributes', content: 'x' }, s1)));
  ok('shell off by default', /Shell is off/.test(await call('execute_command', { command: 'echo hi' }, s1)));
  ok('SSRF ::ffff:7f00:1 blocked', /Blocked|private/i.test(await call('fetch_url', { url: 'https://[::ffff:7f00:1]/' }, s1)));
  ok('secret .env refused in read_file', /Secret file/i.test(await call('read_file', { path: '.env' }, s1)));

  // 2. Web agent compatibility (RFC 9728 OAuth discovery, CORS, HEAD, tools/list, SSE)
  const reg = await fetch(`${B}/oauth/register`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ redirect_uris: ['https://x.example/cb'], token_endpoint_auth_method: 'none' }),
  });
  ok('OAuth register refused without token (HTTP 401)', reg.status === 401, reg.status);
  const wkRes = await fetch(`${B}/.well-known/oauth-protected-resource`);
  const wkAuth = await fetch(`${B}/.well-known/oauth-authorization-server`);
  const wkOpt = await fetch(`${B}/.well-known/oauth-protected-resource`, { method: 'OPTIONS' });
  ok(
    'RFC 9728 /.well-known/* returns clean 404/204 with CORS',
    wkRes.status === 404 &&
      wkRes.headers.get('access-control-allow-origin') === '*' &&
      wkAuth.status === 404 &&
      wkAuth.headers.get('access-control-allow-origin') === '*' &&
      wkOpt.status === 204 &&
      wkOpt.headers.get('access-control-allow-origin') === '*',
    JSON.stringify({ wkRes: wkRes.status, wkAuth: wkAuth.status, wkOpt: wkOpt.status })
  );
  const head = await fetch(`${B}/mcp/${TOKEN}`, { method: 'HEAD' });
  ok('HEAD /mcp/<token> returns 200', head.status === 200 && !!head.headers.get('mcp-protocol-version'));
  await rpc('notifications/initialized', {}, s1);
  const tl = await rpc('tools/list', {}, s1);
  ok('tools/list returns non-empty tool list', Array.isArray(tl.body?.result?.tools) && tl.body.result.tools.length > 0);
  const ssePost = await fetch(`${B}/mcp/${TOKEN}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Accept: 'text/event-stream', 'Mcp-Session-Id': s1 },
    body: JSON.stringify({ jsonrpc: '2.0', id: ++rpcId, method: 'ping', params: {} }),
  });
  const sseTxt = await ssePost.text();
  ok('POST Accept: text/event-stream returns SSE', (ssePost.headers.get('content-type') || '').includes('text/event-stream') && sseTxt.includes('event: message\ndata: '), sseTxt);

  // 3. History & undo
  const w1 = await call('write_file', { path: 'note.txt', content: 'v1' }, s1);
  ok('write_file records change #1', /#1/.test(w1), w1);
  await call('undo_change', {}, s1);
  ok('undo_change removes newly created file', !fs.existsSync(path.join(proj, 'note.txt')));
  const eFail = await call('edit_file', { path: 'hello.txt', edits: [{ old_text: 'hello', new_text: 'changed' }, { old_text: 'missing', new_text: 'x' }] }, s1);
  ok('edit_file all-or-nothing', /not found \(edit 2\)/.test(eFail) && fs.readFileSync(path.join(proj, 'hello.txt'), 'utf8') === 'hello\n', eFail);

  // 4. Multi-agent concurrency stress test (4 agents editing DIFFERENT lines of the SAME file simultaneously + writing own files)
  const agents = await Promise.all(
    [1, 2, 3, 4].map(n => rpc('initialize', { protocolVersion: '2025-06-18', clientInfo: { name: `Worker-${n}` } }))
  );
  const sids = agents.map(a => a.sessionId);
  ok('4 distinct worker session IDs', new Set(sids).size === 4);

  await Promise.all([
    call('edit_file', { path: 'shared.txt', old_text: 'line1: A', new_text: 'line1: A-edited' }, sids[0]),
    call('edit_file', { path: 'shared.txt', old_text: 'line2: B', new_text: 'line2: B-edited' }, sids[1]),
    call('edit_file', { path: 'shared.txt', old_text: 'line3: C', new_text: 'line3: C-edited' }, sids[2]),
    call('edit_file', { path: 'shared.txt', old_text: 'line4: D', new_text: 'line4: D-edited' }, sids[3]),
    call('write_file', { path: 'w0.txt', content: '0' }, sids[0]),
    call('write_file', { path: 'w1.txt', content: '1' }, sids[1]),
    call('write_file', { path: 'w2.txt', content: '2' }, sids[2]),
    call('write_file', { path: 'w3.txt', content: '3' }, sids[3]),
  ]);

  const sharedAfter = fs.readFileSync(path.join(proj, 'shared.txt'), 'utf8');
  ok(
    'concurrent edit_file on same file: ZERO lost updates',
    sharedAfter.includes('line1: A-edited') &&
      sharedAfter.includes('line2: B-edited') &&
      sharedAfter.includes('line3: C-edited') &&
      sharedAfter.includes('line4: D-edited'),
    sharedAfter
  );

  // Verify history journal integrity & strictly monotonic IDs
  const changesText = await call('list_changes', { limit: 50 }, s1);
  const ids = [...changesText.matchAll(/^#(\d+)/gm)].map(m => Number(m[1]));
  const uniqueIds = new Set(ids);
  ok('history journal intact with unique monotonic IDs under concurrent writes', ids.length === 10 && uniqueIds.size === 10, JSON.stringify(ids));

  // Verify session filtering in /api/scene & distinct chats for same client name
  const scW0 = await fetch(`${B}/api/scene?depuis=0&session=${sids[0]}`, { headers: admHdr }).then(r => r.json());
  ok('scene filtered to Worker-1 isolates its events', scW0.evenements.length >= 2 && scW0.evenements.every(e => e.sessionId === sids[0]));

  const chatA = (await rpc('initialize', { protocolVersion: '2025-03-26', clientInfo: { name: 'Gemini Web' } })).sessionId;
  const chatB = (await rpc('initialize', { protocolVersion: '2025-03-26', clientInfo: { name: 'Gemini Web' } })).sessionId;
  await call('plan_manage', { action: 'set', goal: 'Chat A goal', steps: [{ title: 'Step 1' }] }, chatA);
  await call('set_session_title', { title: 'Chat B discussion' }, chatB);
  await call('read_file', { path: 'hello.txt' }, chatB);
  await call('request_access', { kind: 'read_only_override', target: 'hello.txt', reason: 'test session link' }, chatB);
  const scChats = await fetch(`${B}/api/scene?depuis=0`, { headers: admHdr }).then(r => r.json());
  const gemSessions = (scChats.sessions || []).filter(s => String(s.label || '').startsWith('Gemini'));
  const chatASess = gemSessions.find(s => s.id === chatA);
  const chatBSess = gemSessions.find(s => s.id === chatB);
  const chatBReq = (scChats.accessRequests || []).find(r => r.target === 'hello.txt');
  const hasMetaPlan = (scChats.evenements || []).some(e => e.type === 'meta' && e.zone === 'plan' && e.outil === 'plan_manage');
  const hasZoneLu = (scChats.evenements || []).some(e => e.type === 'lu' && e.zone === 'project' && e.chemin === 'hello.txt');
  ok(
    'distinct chats for same client carry conversation titles and link accessRequests to session',
    gemSessions.length >= 2
      && chatASess && chatASess.title === 'Chat A goal'
      && chatBSess && chatBSess.title === 'Chat B discussion' && String(chatBSess.displayName || '').includes('Chat B discussion')
      && chatBReq && chatBReq.sessionId === chatB && String(chatBReq.sessionDisplay || '').includes('Chat B discussion')
      && hasMetaPlan && hasZoneLu,
    JSON.stringify({ gemSessions, chatBReq, hasMetaPlan, hasZoneLu })
  );
  if (chatBReq) {
    await fetch(`${B}/api/access-requests/decide`, {
      method: 'POST',
      headers: { ...admHdr, 'Content-Type': 'application/json' },
      body: JSON.stringify({ id: chatBReq.id, decision: 'deny' })
    });
  }
  const capBad = await fetch(`${B}/api/scene-capture?name=..%2Fsecret.png`, { headers: admHdr });
  ok('scene-capture rejects path traversal (404)', capBad.status === 404, String(capBad.status));

  // 5. Preview server
  const scTree = await fetch(`${B}/api/scene?depuis=0&arbre=1`, { headers: admHdr }).then(r => r.json());
  ok('scene tree excludes .env', scTree.arbre.includes('hello.txt') && !scTree.arbre.some(f => f.includes('.env')));
  const previewUrl = scTree.apercu;
  const pGet = (u, host) =>
    new Promise(resolve => {
      const x = new URL(u);
      http.get({ host: '127.0.0.1', port: x.port, path: x.pathname, headers: host ? { Host: host } : {} }, r => {
        let body = '';
        r.on('data', d => (body += d));
        r.on('end', () => resolve({ code: r.statusCode, body }));
      });
    });
  const pOk = await pGet(previewUrl);
  ok('preview serves index.html', pOk.code === 200 && pOk.body.includes('Rust Preview'), JSON.stringify(pOk));
  ok('preview blocks .env', (await pGet(previewUrl + '.env')).code === 404);
  ok('preview blocks foreign Host header', (await pGet(previewUrl, 'evil.example:80')).code === 404);

  // 6. UI server test (`easy-mcp ui --no-browser`)
  const uiProc = spawn(BIN, ['ui', '--no-browser'], {
    // LOCALAPPDATA too: otherwise the single-instance check finds the user's live UI and the test drives it.
    env: { ...process.env, HOME: home, USERPROFILE: home, XDG_DATA_HOME: home, LOCALAPPDATA: home, EASY_MCP_NO_TS_BOUNCE: '1' },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let uiOut = '';
  uiProc.stdout.on('data', d => (uiOut += d));
  for (let i = 0; i < 40 && !uiOut.includes('http://127.0.0.1:'); i++) await new Promise(r => setTimeout(r, 100));
  const uiUrl = uiOut.trim().split('\n')[0];
  const uObj = new URL(uiUrl);
  const uiTok = uObj.searchParams.get('t');
  const uiBase = `${uObj.protocol}//${uObj.host}`;
  const htmlResp = await fetch(`${uiBase}/`);
  const htmlTxt = await htmlResp.text();
  ok('UI server serves embedded/live index.html', htmlResp.status === 200 && /<!doctype html>/i.test(htmlTxt) && htmlTxt.includes('<title>rebound-mcp</title>'), `${htmlResp.status} ${htmlTxt.slice(0, 80)}`);
  ok('UI /api/etat rejects missing X-Token (401)', (await fetch(`${uiBase}/api/etat`)).status === 401);
  ok('UI /api/show-window rejects missing X-Token (401)', (await fetch(`${uiBase}/api/show-window`, { method: 'POST' })).status === 401);
  const showWinResp = await fetch(`${uiBase}/api/show-window`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: '{}',
  }).then(r => r.json());
  ok('UI /api/show-window responds ok (native=false in headless mode)', showWinResp.ok === true && showWinResp.native === false, JSON.stringify(showWinResp));
  const trayOff = await fetch(`${uiBase}/api/reglages`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ 'easy:ui.trayIcon': 'False' }),
  }).then(r => r.json());
  const cfgTrayOff = await fetch(`${uiBase}/api/config`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  const trayOffVal = (cfgTrayOff.champs || []).find(c => c.k === 'easy:ui.trayIcon')?.valeur;
  const trayOn = await fetch(`${uiBase}/api/reglages`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ 'easy:ui.trayIcon': 'True' }),
  }).then(r => r.json());
  const cfgTrayOn = await fetch(`${uiBase}/api/config`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  const trayOnVal = (cfgTrayOn.champs || []).find(c => c.k === 'easy:ui.trayIcon')?.valeur;
  ok(
    'UI /api/reglages toggles easy:ui.trayIcon False -> True cleanly',
    trayOff.ok === true && trayOffVal === 'False' && trayOn.ok === true && trayOnVal === 'True',
    JSON.stringify({ trayOff, trayOffVal, trayOn, trayOnVal })
  );
  // Relative instructionsFile (e.g. "AGENTS.md") must save cleanly in global settings without requiring an absolute path
  const relInstrSave = await fetch(`${uiBase}/api/reglages`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ 'easy:rules.instructionsFile': 'AGENTS.md' }),
  }).then(r => r.json());
  const relInstrClear = await fetch(`${uiBase}/api/reglages`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ 'easy:rules.instructionsFile': '' }),
  }).then(r => r.json());
  ok(
    'UI /api/reglages allows relative rules.instructionsFile (AGENTS.md) without forcing an absolute path',
    relInstrSave.ok === true && relInstrClear.ok === true,
    JSON.stringify({ relInstrSave, relInstrClear })
  );
  // Tailscale refresh on launch setting: ON by default, toggleable False -> True in global settings
  const cfgTsDef = await fetch(`${uiBase}/api/config`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  const tsDefVal = (cfgTsDef.champs || []).find(c => c.k === 'easy:tailscaleRefreshOnLaunch')?.valeur;
  const tsOff = await fetch(`${uiBase}/api/reglages`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ 'easy:tailscaleRefreshOnLaunch': 'False' }),
  }).then(r => r.json());
  const cfgTsOff = await fetch(`${uiBase}/api/config`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  const tsOffVal = (cfgTsOff.champs || []).find(c => c.k === 'easy:tailscaleRefreshOnLaunch')?.valeur;
  const tsOn = await fetch(`${uiBase}/api/reglages`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ 'easy:tailscaleRefreshOnLaunch': 'True' }),
  }).then(r => r.json());
  ok(
    'UI /api/reglages exposes easy:tailscaleRefreshOnLaunch (default True) and toggles False -> True',
    tsDefVal === 'True' && tsOff.ok === true && tsOffVal === 'False' && tsOn.ok === true,
    JSON.stringify({ tsDefVal, tsOff, tsOffVal, tsOn })
  );
  // autoCleanDeadRootFunnel setting: OFF by default, toggleable True -> False in global settings
  const rootCleanDefVal = (cfgTsDef.champs || []).find(c => c.k === 'easy:autoCleanDeadRootFunnel')?.valeur;
  const rootCleanOn = await fetch(`${uiBase}/api/reglages`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ 'easy:autoCleanDeadRootFunnel': 'True' }),
  }).then(r => r.json());
  const cfgRootCleanOn = await fetch(`${uiBase}/api/config`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  const rootCleanOnVal = (cfgRootCleanOn.champs || []).find(c => c.k === 'easy:autoCleanDeadRootFunnel')?.valeur;
  const rootCleanOff = await fetch(`${uiBase}/api/reglages`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ 'easy:autoCleanDeadRootFunnel': 'False' }),
  }).then(r => r.json());
  ok(
    'UI /api/reglages exposes easy:autoCleanDeadRootFunnel (default False) and toggles True -> False',
    rootCleanDefVal === 'False' && rootCleanOn.ok === true && rootCleanOnVal === 'True' && rootCleanOff.ok === true,
    JSON.stringify({ rootCleanDefVal, rootCleanOn, rootCleanOnVal, rootCleanOff })
  );

  // Studio IDE Mode E2E (Admin-only: create, write with optimistic hash guard, conflict detection, human exec while MCP shell is off, rename, delete)
  const ideCreate = await fetch(`${uiBase}/api/studio-file-op`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ port: PORT, op: 'create', path: 'ide-demo.txt' }),
  }).then(r => r.json());
  const ideRead0 = await fetch(`${uiBase}/api/scene-file?port=${PORT}&path=ide-demo.txt&raw=1`, {
    headers: { 'X-Token': uiTok },
  }).then(r => r.json());
  const ideWrite1 = await fetch(`${uiBase}/api/studio-write`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ port: PORT, path: 'ide-demo.txt', content: 'hello studio ide\n', expectedHash: ideRead0.hash }),
  }).then(r => r.json());
  const ideConflict = await fetch(`${uiBase}/api/studio-write`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ port: PORT, path: 'ide-demo.txt', content: 'stale overwrite', expectedHash: ideRead0.hash }),
  }).then(r => r.json());
  const ideExec = await fetch(`${uiBase}/api/studio-exec`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ port: PORT, command: 'echo studio-ide-cmd-ok', waitMs: 4000 }),
  }).then(r => r.json());
  const ideRename = await fetch(`${uiBase}/api/studio-file-op`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ port: PORT, op: 'rename', path: 'ide-demo.txt', newPath: 'ide-renamed.txt' }),
  }).then(r => r.json());
  const ideDel = await fetch(`${uiBase}/api/studio-file-op`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ port: PORT, op: 'delete', path: 'ide-renamed.txt' }),
  }).then(r => r.json());
  ok(
    'Studio IDE Mode: create, hash-guarded write, conflict detection, human exec (with MCP shell off), rename & delete work end-to-end',
    ideCreate.ok === true &&
      typeof ideRead0.hash === 'string' && ideRead0.hash.length === 64 &&
      ideWrite1.ok === true && ideWrite1.changeId > 0 &&
      ideConflict.ok === false && ideConflict.conflict === true &&
      ideExec.ok === true && ideExec.done === true && String(ideExec.output || '').includes('studio-ide-cmd-ok') &&
      ideRename.ok === true && ideRename.path === 'ide-renamed.txt' &&
      ideDel.ok === true && !fs.existsSync(path.join(proj, 'ide-renamed.txt')),
    JSON.stringify({ ideCreate, ideWrite1, ideConflict, ideExec, ideRename, ideDel })
  );
  // Single-instance check: a second `ui --no-browser` with the same LOCALAPPDATA reuses the existing UI server
  const uiSecond = spawnSync(BIN, ['ui', '--no-browser'], {
    env: { ...process.env, HOME: home, USERPROFILE: home, XDG_DATA_HOME: home, LOCALAPPDATA: home },
    encoding: 'utf8',
    timeout: 8000,
  });
  ok(
    'UI single-instance reuses existing server instead of spawning a second one',
    uiSecond.status === 0 && (uiSecond.stdout || '').trim() === uiUrl,
    `status=${uiSecond.status} out=${(uiSecond.stdout || '').trim()} expected=${uiUrl}`
  );
  const cfgResp = await fetch(`${uiBase}/api/config`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  const keys = Array.isArray(cfgResp.champs) ? cfgResp.champs.map(c => c.k) : [];
  const lectureField = (cfgResp.champs || []).find(c => c.k === 'easy:lecture');
  const uniqueKeys = new Set(keys);
  const allTranslated = (cfgResp.champs || []).every(c => c.k && c.libelle && !String(c.libelle).startsWith('cfg.'));
  const hasEssentialAndGroups = (cfgResp.champs || []).some(c => c.niveau === 'essentiel') &&
    (cfgResp.champs || []).some(c => c.niveau === 'avance') &&
    (cfgResp.champs || []).every(c => !!c.groupeCle);
  const engineField = (cfgResp.champs || []).find(c => c.k === 'bac:moteur');
  const engineChoices = (engineField?.choix || []).map(x => x.v);
  ok(
    'UI /api/config returns unique, translated settings fields (incl. security, OCR/images & sandbox alternatives) & themes',
    keys.length >= 40 &&
      uniqueKeys.size === keys.length &&
      allTranslated &&
      hasEssentialAndGroups &&
      lectureField &&
      lectureField.type === 'dossiers-map' &&
      keys.includes('bac:binaireConteneur') &&
      ['auto', 'none', 'docker', 'podman', 'nerdctl', 'custom'].every(e => engineChoices.includes(e)) &&
      keys.includes('easy:portFunnel') &&
      keys.includes('easy:ui.trayIcon') &&
      keys.includes('easy:budgetAppelMs') &&
      keys.includes('easy:historyMaxChanges') &&
      keys.includes('easy:disableShell') &&
      keys.includes('easy:readOnly') &&
      keys.includes('easy:trustMode') &&
      keys.includes('easy:allowOauth') &&
      keys.includes('easy:allowPrivateNetwork') &&
      keys.includes('easy:skipJail') &&
      keys.includes('easy:rules.autoDiscoverSkills') &&
      keys.includes('easy:rules.autoDiscoverHooks') &&
      keys.includes('easy:rules.autoInjectProjectContext') &&
      keys.includes('easy:rules.blockUnsafeGit') &&
      keys.includes('easy:rules.allowSecretFiles') &&
      keys.includes('easy:rules.allowUnsafeHostGit') &&
      keys.includes('easy:rules.skillDirs') &&
      keys.includes('easy:rules.autoDiscoverMcp') &&
      keys.includes('easy:rules.ocrExternalImages') &&
      keys.includes('easy:rules.passExternalImages') &&
      keys.includes('easy:rules.mcpConfigFiles') &&
      keys.includes('easy:rules.blockedPaths') &&
      keys.includes('easy:rules.readOnlyFiles') &&
      keys.includes('easy:rules.warnOnRead') &&
      keys.includes('easy:rules.blockedCommands') &&
      keys.includes('easy:rules.preToolHook') &&
      keys.includes('easy:rules.postToolHook') &&
      keys.includes('easy:rules.instructionsFile') &&
      keys.includes('easy:rules.extraInstructions') &&
      keys.includes('bac:superviseur.demarrageWindows') &&
      keys.includes('bac:moteur') &&
      keys.includes('bac:wslDistro') &&
      keys.includes('bac:wslReseau') &&
      keys.includes('bac:outils') &&
      keys.includes('bac:drive.distant') &&
      keys.includes('bac:drive.sauvegardes') &&
      keys.includes('bac:drive.maxSuppressions') &&
      keys.includes('bac:conteneurTravail') &&
      keys.includes('bac:conteneurGarde') &&
      keys.includes('bac:volumeCaches') &&
      keys.includes('bac:autoriserReseauLocal') &&
      keys.includes('bac:worktreeParSeance') &&
      Array.isArray(cfgResp.themes),
    `${keys.length} fields`
  );
  const extDir1 = fs.mkdtempSync(path.join(os.tmpdir(), 'easymcp-ext1-'));
  const extDir2 = fs.mkdtempSync(path.join(os.tmpdir(), 'easymcp-ext2-'));
  const saveOk = await fetch(`${uiBase}/api/reglages`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ 'easy:lecture': JSON.stringify({ docs: extDir1, shared_notes: extDir2 }) }),
  }).then(r => r.json());
  const cfgAfter = await fetch(`${uiBase}/api/config`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  const savedLecture = JSON.parse((cfgAfter.champs.find(c => c.k === 'easy:lecture') || {}).valeur || '{}');
  ok(
    'UI /api/reglages saves dynamic multi-folder easy:lecture list',
    saveOk.ok === true && !!savedLecture.docs && !!savedLecture.shared_notes,
    JSON.stringify({ saveOk, savedLecture })
  );
  const saveBad = await fetch(`${uiBase}/api/reglages`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ 'easy:lecture': JSON.stringify({ 'bad alias!': extDir1 }) }),
  }).then(r => r.json());
  ok('UI /api/reglages rejects invalid external folder alias', saveBad.ok === false && Array.isArray(saveBad.erreurs) && saveBad.erreurs.length === 1, JSON.stringify(saveBad));
  fs.writeFileSync(path.join(extDir1, 'hot.txt'), 'hot-reloaded-ok');
  const hotRead = await call('read_file', { path: '@docs/hot.txt' }, s1);
  ok('MCP server hot-reloads newly added @docs external folder without restart', hotRead.includes('hot-reloaded-ok'), hotRead);
  rmTemp(extDir1);
  rmTemp(extDir2);
  const mcpResp = await fetch(`${uiBase}/api/mcp`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  ok(
    'UI /api/mcp discovers running Rust MCP instance & contract fields',
    mcpResp.enMarche === true &&
      mcpResp.port === PORT &&
      typeof mcpResp.appels === 'number' &&
      typeof mcpResp.erreurs === 'number' &&
      typeof mcpResp.shell === 'boolean' &&
      Array.isArray(mcpResp.derniers) &&
      (mcpResp.derniers.length === 0 || (typeof mcpResp.derniers[0].ok === 'boolean' && typeof mcpResp.derniers[0].ms === 'number')),
    JSON.stringify(mcpResp).slice(0, 300)
  );

  // Favicon (/favicon.ico multi-size ICO) & Permanent folder instances CRUD
  const favResp = await fetch(`${uiBase}/favicon.ico`);
  const favBuf = Buffer.from(await favResp.arrayBuffer());
  ok(
    'UI /favicon.ico serves multi-size Windows ICO',
    favResp.status === 200 && (favResp.headers.get('content-type') || '').includes('icon') && favBuf.length > 64 && favBuf[0] === 0 && favBuf[1] === 0 && favBuf[2] === 1 && favBuf[3] === 0,
    `status=${favResp.status} len=${favBuf.length}`
  );
  const permDir = fs.mkdtempSync(path.join(os.tmpdir(), 'rebound-perm-'));
  const permAdd = await fetch(`${uiBase}/api/action`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ nom: 'ajouter-permanente', dossier: permDir, slug: 'Mon Dossier', demarrer: false, autostart: true }),
  }).then(r => r.json());
  const mcpAfterAdd = await fetch(`${uiBase}/api/mcp`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  const permItem = (mcpAfterAdd.permanentes || []).find(p => p.slug === 'mon-dossier');
  ok(
    'UI permanent folders: add creates slugged entry without exposing token',
    permAdd.ok === true && !!permItem && permItem.port >= 9501 && !('token' in permItem) && permItem.linkReady === false && (permItem.lienApercu || '').includes('/mon-dossier/mcp/'),
    JSON.stringify({ permAdd, permItem })
  );
  if (permItem) {
    // Link safety: copying a stopped permanent project's MCP link must be refused
    const copyStopped = await fetch(`${uiBase}/api/action`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
      body: JSON.stringify({ nom: 'lien-permanente', id: permItem.id }),
    }).then(r => r.json());
    ok(
      'UI link safety: refuses copying MCP link of a stopped permanent project',
      copyStopped.ok === false,
      JSON.stringify(copyStopped)
    );
    const permToggle = await fetch(`${uiBase}/api/action`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
      body: JSON.stringify({ nom: 'basculer-autostart', id: permItem.id, autostart: false }),
    }).then(r => r.json());
    const permDel = await fetch(`${uiBase}/api/action`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
      body: JSON.stringify({ nom: 'supprimer-permanente', id: permItem.id }),
    }).then(r => r.json());
    const mcpAfterDel = await fetch(`${uiBase}/api/mcp`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
    ok(
      'UI permanent folders: toggle autostart and remove work cleanly',
      permToggle.ok === true && permDel.ok === true && !(mcpAfterDel.permanentes || []).some(p => p.id === permItem.id),
      JSON.stringify({ permToggle, permDel })
    );
  }
  rmTemp(permDir);

  // Environment detection (/api/env), onboarding & settingsView prefs, alternative engines, and live link verification
  const envResp = await fetch(`${uiBase}/api/env`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  ok(
    'UI /api/env detects OS, sandbox runtimes, tunnels, and recommended engine/tunnel',
    typeof envResp.os === 'string' &&
      typeof envResp.dockerInstalled === 'boolean' &&
      typeof envResp.podmanInstalled === 'boolean' &&
      typeof envResp.nerdctlInstalled === 'boolean' &&
      typeof envResp.recommendedEngine === 'string' &&
      ['cloudflare', 'funnel'].includes(envResp.recommendedTunnel),
    JSON.stringify(envResp)
  );
  const prefsSave = await fetch(`${uiBase}/api/prefs`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ onboardingDone: true, settingsView: 'all', projectsSort: 'nom-asc' }),
  }).then(r => r.json());
  ok(
    'UI /api/prefs persists onboardingDone, settingsView, and projectsSort',
    prefsSave.ok === true &&
      prefsSave.prefs?.onboardingDone === true &&
      prefsSave.prefs?.settingsView === 'all' &&
      prefsSave.prefs?.projectsSort === 'nom-asc',
    JSON.stringify(prefsSave)
  );
  // Permanent startup resilience: refuse non-rebound port occupant, recover orphaned easy-mcp missing admin-*.json
  {
    const net = require('net');
    const orphanDir = fs.mkdtempSync(path.join(os.tmpdir(), 'rebound-orphan-'));
    const orphanPort = await freePort();
    const permJsonPath = path.join(home, '.easy-mcp', 'permanent-instances.json');
    const prevPermRaw = fs.existsSync(permJsonPath) ? fs.readFileSync(permJsonPath, 'utf8') : null;
    const orphanId = 'orphan01';
    fs.writeFileSync(
      permJsonPath,
      JSON.stringify([{ id: orphanId, slug: 'orphan-test', folder: orphanDir, port: orphanPort, token: 'orphantok123456', autostart: false }], null, 2)
    );
    await fetch(`${uiBase}/api/reglages`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
      body: JSON.stringify({ _project: orphanDir, 'easy:tunnel': 'none' }),
    });
    // 1. Non-rebound TCP server on the port must be rejected safely (not killed)
    const blocker = net.createServer();
    await new Promise(res => blocker.listen(orphanPort, '127.0.0.1', res));
    const blockedStart = await fetch(`${uiBase}/api/action`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
      body: JSON.stringify({ nom: 'demarrer-permanente', id: orphanId }),
    }).then(r => r.json());
    const blockerStillListening = blocker.listening;
    await new Promise(res => blocker.close(res));
    ok(
      'UI permanent start refuses port held by non-rebound process without killing it',
      blockedStart.ok === false && blockerStillListening === true,
      JSON.stringify({ blockedStart, blockerStillListening })
    );
    // 2. Orphaned easy-mcp on the port without admin-<port>.json must be recovered cleanly
    const orphanChild = spawn(
      BIN,
      ['serve', orphanDir, '--port', String(orphanPort), '--no-tunnel', '--no-open'],
      { env: { ...process.env, HOME: home, USERPROFILE: home, XDG_DATA_HOME: home, LOCALAPPDATA: home, EASY_MCP_TOKEN: 'orphantok123456' }, stdio: ['ignore', 'ignore', 'ignore'] }
    );
    const orphanAdmPath = path.join(home, '.easy-mcp', `admin-${orphanPort}.json`);
    for (let i = 0; i < 50 && !fs.existsSync(orphanAdmPath); i++) await new Promise(r => setTimeout(r, 100));
    if (fs.existsSync(orphanAdmPath)) fs.unlinkSync(orphanAdmPath);
    const recoveredStart = await fetch(`${uiBase}/api/action`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
      body: JSON.stringify({ nom: 'demarrer-permanente', id: orphanId }),
    }).then(r => r.json());
    const mcpRecovered = await fetch(`${uiBase}/api/mcp`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
    const recoveredEntry = (mcpRecovered.permanentes || []).find(p => p.id === orphanId);
    await fetch(`${uiBase}/api/action`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
      body: JSON.stringify({ nom: 'arreter-permanente', id: orphanId }),
    });
    await killAndWait(orphanChild);
    if (prevPermRaw === null) { try { fs.unlinkSync(permJsonPath); } catch {} }
    else fs.writeFileSync(permJsonPath, prevPermRaw);
    rmTemp(orphanDir);
    ok(
      'UI permanent start recovers orphaned easy-mcp process missing admin-<port>.json',
      recoveredStart.ok === true && recoveredEntry?.actif === true && fs.existsSync(orphanAdmPath),
      JSON.stringify({ recoveredStart, recoveredEntry, admExists: fs.existsSync(orphanAdmPath) })
    );
  }
  const saveAltEngines = await fetch(`${uiBase}/api/reglages`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ _project: proj, 'bac:moteur': 'custom', 'bac:binaireConteneur': 'finch' }),
  }).then(r => r.json());
  const cfgAltProj = await fetch(`${uiBase}/api/config?project=${encodeURIComponent(proj)}`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  const altEngVal = cfgAltProj.champs.find(c => c.k === 'bac:moteur')?.valeur;
  const altCliVal = cfgAltProj.champs.find(c => c.k === 'bac:binaireConteneur')?.valeur;
  await fetch(`${uiBase}/api/reglages`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ _project: proj, _resetAll: true }),
  });
  ok(
    'UI /api/reglages accepts custom/alternative container engine and CLI binary per project',
    saveAltEngines.ok === true && altEngVal === 'custom' && altCliVal === 'finch',
    JSON.stringify({ saveAltEngines, altEngVal, altCliVal })
  );
  // Running local (--no-tunnel) instance exposes a verified local MCP link
  const mcpLocalCheck = await fetch(`${uiBase}/api/mcp?port=${PORT}`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  const snipsLocal = await fetch(`${uiBase}/api/snippets?port=${PORT}`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  ok(
    'UI link safety: running local (--no-tunnel) instance has lienValide=true and valid local snippet',
    mcpLocalCheck.lienValide === true &&
      typeof mcpLocalCheck.lien === 'string' &&
      mcpLocalCheck.lien.includes(`127.0.0.1:${PORT}/mcp/`) &&
      snipsLocal.linkValid === true &&
      snipsLocal.mcpUrl === mcpLocalCheck.lien &&
      snipsLocal.localMcpUrl === mcpLocalCheck.lien &&
      typeof snipsLocal.aiStudioBundle === 'string' &&
      snipsLocal.aiStudioBundle.includes('"reboundAiStudio"') &&
      typeof snipsLocal.geminiCli === 'string' &&
      snipsLocal.geminiCli.includes('"httpUrl"'),
    JSON.stringify({ lienValide: mcpLocalCheck.lienValide, lien: mcpLocalCheck.lien, snipsLocal })
  );
  // Extension origin on local /mcp/<token> is allowed (AI Studio bridge), while cross-site web origins and admin routes stay 403
  const rustExtInit = await fetch(`http://127.0.0.1:${PORT}/mcp/${TOKEN}`, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      Accept: 'application/json, text/event-stream',
      Origin: 'chrome-extension://abcdefghijklmnopabcdefghijklmnop',
      'Sec-Fetch-Site': 'cross-site',
    },
    body: JSON.stringify({
      jsonrpc: '2.0',
      id: 910,
      method: 'initialize',
      params: { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'Google AI Studio', version: '1.0.0' } },
    }),
  });
  const rustWebBlocked = await fetch(`http://127.0.0.1:${PORT}/mcp/${TOKEN}`, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      Origin: 'https://evil.example',
      'Sec-Fetch-Site': 'cross-site',
    },
    body: JSON.stringify({ jsonrpc: '2.0', id: 911, method: 'tools/list', params: {} }),
  });
  const rustAdminBlocked = await fetch(`http://127.0.0.1:${PORT}/api/shutdown`, {
    method: 'POST',
    headers: {
      Origin: 'chrome-extension://abcdefghijklmnopabcdefghijklmnop',
      'Sec-Fetch-Site': 'cross-site',
    },
  });
  ok(
    'Rust server allows chrome-extension:// on /mcp (AI Studio bridge) while blocking cross-site web & admin requests',
    rustExtInit.status === 200 && rustWebBlocked.status === 403 && rustAdminBlocked.status === 403,
    JSON.stringify({ rustExtInit: rustExtInit.status, rustWebBlocked: rustWebBlocked.status, rustAdminBlocked: rustAdminBlocked.status })
  );
  const aiStudioStatus = await fetch(`${uiBase}/api/aistudio/status`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  const aiStudioPrefsRes = await fetch(`${uiBase}/api/action`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ nom: 'aistudio-prefs', browser: 'brave', persistent: true, autoApproveCdpPrompt: true }),
  }).then(r => r.json());
  const aiStudioPrefsReset = await fetch(`${uiBase}/api/action`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ nom: 'aistudio-prefs', browser: 'auto', persistent: false, autoApproveCdpPrompt: false }),
  }).then(r => r.json());
  ok(
    'UI /api/aistudio/status reports zero-extension CDP bridge state, openWindows/attachedTabList, installedBrowsers & persists target browser/persistent/autoApproveCdpPrompt prefs',
    aiStudioStatus &&
      aiStudioStatus.phase === 'idle' &&
      aiStudioStatus.connected === false &&
      Array.isArray(aiStudioStatus.detectedBrowsers) &&
      Array.isArray(aiStudioStatus.openWindows) &&
      Array.isArray(aiStudioStatus.attachedTabList) &&
      Array.isArray(aiStudioStatus.installedBrowsers) &&
      aiStudioPrefsRes &&
      aiStudioPrefsRes.ok === true &&
      aiStudioPrefsRes.status &&
      aiStudioPrefsRes.status.selectedBrowser === 'brave' &&
      aiStudioPrefsRes.status.persistent === true &&
      aiStudioPrefsRes.status.autoApproveCdpPrompt === true &&
      aiStudioPrefsReset &&
      aiStudioPrefsReset.status &&
      aiStudioPrefsReset.status.selectedBrowser === 'auto' &&
      aiStudioPrefsReset.status.persistent === false &&
      aiStudioPrefsReset.status.autoApproveCdpPrompt === false,
    JSON.stringify({ aiStudioStatus, aiStudioPrefsRes, aiStudioPrefsReset })
  );
  // Config/data directory API + Debug mode API (with token redaction)
  const dataDirGet = await fetch(`${uiBase}/api/data-dir`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  const customCfgDir = path.join(home, 'custom-rebound-cfg');
  const dataDirSet = await fetch(`${uiBase}/api/data-dir`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ path: customCfgDir, migrate: true }),
  }).then(r => r.json());
  const dataDirReset = await fetch(`${uiBase}/api/data-dir`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ reset: true, migrate: false }),
  }).then(r => r.json());
  ok(
    'UI /api/data-dir inspects, switches + migrates custom config folder, and resets cleanly',
    dataDirGet.writable === true &&
      dataDirSet.ok === true &&
      fs.existsSync(customCfgDir) &&
      dataDirSet.status &&
      dataDirSet.status.isCustom === true &&
      dataDirReset.ok === true &&
      dataDirReset.status &&
      dataDirReset.status.isCustom === false,
    JSON.stringify({ dataDirGet, dataDirSet, dataDirReset })
  );
  // ajouter-permanente: accepts quoted paths and flags duplicates with alreadyExists: true
  const quotedProjDir = path.join(home, 'Projet Accentue Ete');
  fs.mkdirSync(quotedProjDir, { recursive: true });
  const permQuotedAdd = await fetch(`${uiBase}/api/action`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ nom: 'ajouter-permanente', dossier: `"${quotedProjDir}"`, slug: '', demarrer: false, autostart: false }),
  }).then(r => r.json());
  const permQuotedDup = await fetch(`${uiBase}/api/action`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ nom: 'ajouter-permanente', dossier: quotedProjDir, slug: '', demarrer: false, autostart: false }),
  }).then(r => r.json());
  ok(
    'UI ajouter-permanente strips quotes on folder path and returns alreadyExists=true on duplicates',
    permQuotedAdd.ok === true && permQuotedDup.ok === false && permQuotedDup.alreadyExists === true,
    JSON.stringify({ permQuotedAdd, permQuotedDup })
  );

  // Project removal choice (keep config vs wipe config) + network check endpoints
  const purgeDir = path.join(home, 'purge-cfg-test');
  fs.mkdirSync(purgeDir, { recursive: true });
  fs.writeFileSync(path.join(purgeDir, 'keep.txt'), 'user-file-untouched');
  const purgeAdd1 = await fetch(`${uiBase}/api/action`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ nom: 'ajouter-permanente', dossier: purgeDir, slug: 'purge-test', demarrer: false, autostart: false }),
  }).then(r => r.json());
  await fetch(`${uiBase}/api/reglages`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ _project: purgeDir, 'easy:readOnly': true }),
  });
  await fetch(`${uiBase}/api/favoris`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ dossier: purgeDir, action: 'add' }),
  });
  const mcpBeforeKeep = await fetch(`${uiBase}/api/mcp`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  const itemKeep = (mcpBeforeKeep.permanentes || []).find(p => p.slug === 'purge-test');
  const delKeep = await fetch(`${uiBase}/api/action`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ nom: 'supprimer-permanente', id: itemKeep?.id || '', supprimerConfig: false }),
  }).then(r => r.json());
  await fetch(`${uiBase}/api/action`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ nom: 'ajouter-permanente', dossier: purgeDir, slug: 'purge-test', demarrer: false, autostart: false }),
  });
  const mcpAfterKeepReadd = await fetch(`${uiBase}/api/mcp`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  const itemReadded = (mcpAfterKeepReadd.permanentes || []).find(p => p.slug === 'purge-test');
  const delPurge = await fetch(`${uiBase}/api/action`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ nom: 'supprimer-permanente', id: itemReadded?.id || '', supprimerConfig: true }),
  }).then(r => r.json());
  await fetch(`${uiBase}/api/action`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ nom: 'ajouter-permanente', dossier: purgeDir, slug: 'purge-test-clean', demarrer: false, autostart: false }),
  });
  const mcpAfterPurgeReadd = await fetch(`${uiBase}/api/mcp`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  const itemClean = (mcpAfterPurgeReadd.permanentes || []).find(p => p.slug === 'purge-test-clean');
  const favAfterPurge = await fetch(`${uiBase}/api/favoris`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  if (itemClean) {
    await fetch(`${uiBase}/api/action`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
      body: JSON.stringify({ nom: 'supprimer-permanente', id: itemClean.id, supprimerConfig: true }),
    });
  }
  const netCheck = await fetch(`${uiBase}/api/action`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ nom: 'verifier-reseau' }),
  }).then(r => r.json());
  const etatWithNet = await fetch(`${uiBase}/api/etat`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  const refreshTunLocal = await fetch(`${B}/api/refresh-tunnel`, {
    method: 'POST',
    headers: { ...admHdr, 'Content-Type': 'application/json' },
    body: '{}',
  }).then(r => r.json());
  const wkResp = await fetch(`${B}/.well-known/oauth-protected-resource`);
  ok(
    'UI project deletion choice (keep vs purge config) and network resilience endpoints work cleanly',
    purgeAdd1.ok === true &&
      (itemKeep?.overrideCount || 0) > 0 &&
      delKeep.ok === true &&
      delKeep.purgedConfig === false &&
      (itemReadded?.overrideCount || 0) > 0 &&
      delPurge.ok === true &&
      delPurge.purgedConfig === true &&
      (itemClean?.overrideCount || 0) === 0 &&
      !(favAfterPurge.favoris || []).some(f => f.toLowerCase().includes('purge-cfg-test')) &&
      fs.readFileSync(path.join(purgeDir, 'keep.txt'), 'utf8') === 'user-file-untouched' &&
      netCheck.ok === true &&
      typeof etatWithNet.reseau?.enLigne === 'boolean' &&
      etatWithNet.reseau?.rootRouteBlocked === false &&
      wkResp.status === 404 &&
      refreshTunLocal.success === true &&
      refreshTunLocal.tunnelMode === 'none',
    JSON.stringify({ delKeep, itemReaddedOv: itemReadded?.overrideCount, delPurge, itemCleanOv: itemClean?.overrideCount, netCheck, reseau: etatWithNet.reseau, wkStatus: wkResp.status, refreshTunLocal })
  );
  const dbgOn = await fetch(`${uiBase}/api/debug`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ action: 'toggle', enabled: true }),
  }).then(r => r.json());
  await fetch(`${uiBase}/api/debug`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ action: 'client_error', level: 'ERROR', scope: 'ui.test', message: 'Boom /mcp/secret1234567890abcdef' }),
  });
  const dbgRead = await fetch(`${uiBase}/api/debug?limit=30&level=DEBUG`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  const dbgOff = await fetch(`${uiBase}/api/debug`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ action: 'toggle', enabled: false }),
  }).then(r => r.json());
  const hasRedacted = Array.isArray(dbgRead.entries) && dbgRead.entries.some(e => e.scope === 'ui.test' && e.message.includes('/mcp/[REDACTED]') && !e.message.includes('secret1234567890abcdef'));
  ok(
    'UI /api/debug toggles verbose tracing, captures client errors, and redacts tokens',
    dbgOn.ok === true && dbgRead.enabled === true && hasRedacted && dbgOff.ok === true && dbgOff.status.enabled === false,
    JSON.stringify({ dbgOn: dbgOn.ok, enabled: dbgRead.enabled, hasRedacted, dbgOff: dbgOff.status?.enabled })
  );
  // Running Funnel instance with no live Funnel route must refuse copy and report lienValide=false
  // (EASY_MCP_TAILSCALE points to a nonexistent binary so host Tailscale Funnel is never touched)
  const deadFunnelPort = await freePort();
  const deadFunnelSrv = spawn(
    BIN,
    ['serve', proj, '--port', String(deadFunnelPort), '--funnel', '--no-open'],
    { env: { ...process.env, HOME: home, USERPROFILE: home, XDG_DATA_HOME: home, LOCALAPPDATA: home, EASY_MCP_TOKEN: TOKEN, EASY_MCP_TAILSCALE: 'rebound-nonexistent-tailscale-bin' }, stdio: ['ignore', 'pipe', 'pipe'] }
  );
  let dfLog = '';
  deadFunnelSrv.stdout.on('data', d => (dfLog += d));
  deadFunnelSrv.stderr.on('data', d => (dfLog += d));
  for (let i = 0; i < 40 && !dfLog.includes(String(deadFunnelPort)); i++) await new Promise(r => setTimeout(r, 100));
  const mcpDeadFunnel = await fetch(`${uiBase}/api/mcp?port=${deadFunnelPort}`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  const copyDeadFunnel = await fetch(`${uiBase}/api/action`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ nom: 'lien', port: deadFunnelPort }),
  }).then(r => r.json());
  const snipsDeadFunnel = await fetch(`${uiBase}/api/snippets?port=${deadFunnelPort}`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  try {
    const dfAdm = JSON.parse(fs.readFileSync(path.join(home, '.easy-mcp', `admin-${deadFunnelPort}.json`), 'utf8'));
    await fetch(`http://127.0.0.1:${deadFunnelPort}/api/shutdown`, { method: 'POST', headers: { 'X-Easy-Mcp-Admin': dfAdm.admin } });
  } catch {}
  await killAndWait(deadFunnelSrv, 3000, 1000);
  ok(
    'UI link safety: refuses copying MCP link when Funnel route is down (action + /api/mcp + /api/snippets)',
    mcpDeadFunnel.lienValide === false &&
      copyDeadFunnel.ok === false &&
      snipsDeadFunnel.linkValid === false &&
      snipsDeadFunnel.mcpUrl === '',
    JSON.stringify({ lienValide: mcpDeadFunnel.lienValide, copyDeadFunnel, snipsDeadFunnel })
  );

  // CLI doctor --json + CLI init --json (golden setup for humans & AI agents, fully isolated in temp HOME)
  const cliTmpHome = fs.mkdtempSync(path.join(os.tmpdir(), 'rebound-cli-init-'));
  const cliProj = path.join(cliTmpHome, 'my-app');
  const cliDocs = path.join(cliTmpHome, 'shared-docs');
  fs.mkdirSync(path.join(cliTmpHome, 'Desktop'), { recursive: true });
  fs.mkdirSync(cliProj, { recursive: true });
  fs.mkdirSync(cliDocs, { recursive: true });
  const cliEnv = {
    ...process.env,
    HOME: cliTmpHome,
    USERPROFILE: cliTmpHome,
    XDG_DATA_HOME: cliTmpHome,
    LOCALAPPDATA: cliTmpHome,
    EASY_MCP_SKIP_ENV_PROBES: '1',
  };
  const initResRaw = execFileSync(
    BIN,
    [
      'init',
      '--engine', 'none',
      '--tunnel', 'cloudflare',
      '--trust', 'undoable',
      '--lang', 'fr',
      '--tray', 'true',
      '--add-project', cliProj,
      '--slug', 'mon-app',
      '--read-only-folder', `docs=${cliDocs}`,
      '--shortcut',
      '--mark-onboarded',
      '--json',
    ],
    { env: cliEnv, encoding: 'utf8', cwd: cliTmpHome }
  );
  const initJson = JSON.parse(initResRaw);
  const docResRaw = execFileSync(BIN, ['doctor', '--json'], { env: cliEnv, encoding: 'utf8', cwd: cliTmpHome });
  const docJson = JSON.parse(docResRaw);
  // --config-dir must stay process-scoped and never mutate the global data-dir.txt pointer
  const oneOffCfgDir = path.join(cliTmpHome, 'one-off-cfg');
  const oneOffDoc = JSON.parse(
    execFileSync(BIN, ['--config-dir', oneOffCfgDir, 'doctor', '--json'], { env: cliEnv, encoding: 'utf8', cwd: cliTmpHome })
  );
  const globalPtrAfterCli = path.join(cliTmpHome, 'rebound-mcp', 'data-dir.txt');
  ok(
    'CLI --config-dir applies to current process only without mutating global data-dir.txt',
    oneOffDoc && String(oneOffDoc.configPath || '').toLowerCase().includes('one-off-cfg') && !fs.existsSync(globalPtrAfterCli),
    JSON.stringify({ configPath: oneOffDoc?.configPath, ptrExists: fs.existsSync(globalPtrAfterCli) })
  );
  // Idempotency: running init a second time does not duplicate the permanent project
  const initSecond = JSON.parse(
    execFileSync(BIN, ['init', '--add-project', cliProj, '--json'], { env: cliEnv, encoding: 'utf8', cwd: cliTmpHome })
  );
  ok(
    'CLI init + doctor --json configure golden no-Docker setup, permanent project, @docs, shortcut & idempotency',
    initJson.ok === true &&
      initJson.projects?.[0]?.slug === 'mon-app' &&
      initJson.projects?.[0]?.created === true &&
      initSecond.projects?.[0]?.created === false &&
      fs.existsSync(initJson.shortcutPath) &&
      docJson.configured?.tunnel === 'cloudflare' &&
      docJson.configured?.trustMode === 'undoable' &&
      docJson.environment?.shortcutExists === true &&
      typeof docJson.publicFunnelCheck?.checked === 'boolean' &&
      Array.isArray(docJson.permanentProjects) &&
      docJson.permanentProjects.length === 1,
    JSON.stringify({ initJson, docCfg: docJson.configured, envShort: docJson.environment?.shortcutExists, perms: docJson.permanentProjects })
  );
  rmTemp(cliTmpHome);

  // UI actions: verifier-tunnel & creer-raccourci
  fs.mkdirSync(path.join(home, 'Desktop'), { recursive: true });
  const scResp = await fetch(`${uiBase}/api/action`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ nom: 'creer-raccourci' }),
  }).then(r => r.json());
  const tunResp = await fetch(`${uiBase}/api/action`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ nom: 'verifier-tunnel', open: false }),
  }).then(r => r.json());
  ok(
    'UI actions creer-raccourci & verifier-tunnel create desktop launcher and return Tailscale Funnel health',
    scResp.ok === true &&
      typeof scResp.path === 'string' &&
      fs.existsSync(scResp.path) &&
      scResp.env?.shortcutExists === true &&
      typeof tunResp.health?.installed === 'boolean' &&
      typeof tunResp.health?.funnelEnabled === 'boolean',
    JSON.stringify({ scResp, tunHealth: tunResp.health })
  );

  // v3.13.0 QoL endpoints: /api/doctor, /api/config-backup & /api/config-restore, /api/project-icon, renommer-permanente, /api/mcp-annuler-tout, gitBranch
  const uiDoctor = await fetch(`${uiBase}/api/doctor`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  ok(
    'UI /api/doctor returns version, configured settings, environment, publicFunnelCheck, and nextSteps',
    typeof uiDoctor.version === 'string' &&
      typeof uiDoctor.configured?.tunnel === 'string' &&
      typeof uiDoctor.environment?.os === 'string' &&
      typeof uiDoctor.publicFunnelCheck?.checked === 'boolean' &&
      uiDoctor.publicFunnelCheck?.rootRouteBlocked === false &&
      Array.isArray(uiDoctor.nextSteps),
    JSON.stringify({ version: uiDoctor.version, configured: uiDoctor.configured, pfc: uiDoctor.publicFunnelCheck })
  );

  const backupJson = await fetch(`${uiBase}/api/config-backup`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  const badRestore = await fetch(`${uiBase}/api/config-restore`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ format: 'wrong' }),
  }).then(r => r.json());
  const goodRestore = await fetch(`${uiBase}/api/config-restore`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({
      format: 'rebound-mcp-backup',
      version: 1,
      uiPrefs: { projectsSort: 'port' },
      projects: [],
    }),
  }).then(r => r.json());
  ok(
    'UI /api/config-backup omits secrets and /api/config-restore validates format & restores prefs',
    backupJson.format === 'rebound-mcp-backup' &&
      !backupJson.config?.token &&
      !backupJson.config?.adminToken &&
      (backupJson.projects || []).every(p => !p.token) &&
      badRestore.ok === false &&
      goodRestore.ok === true,
    JSON.stringify({ fmt: backupJson.format, badRestore, goodRestore })
  );

  // v3.24.0 Updater status & prefs endpoints (ETag/channel/autoCheck/autoDownload + live progress shape)
  const updStatus = await fetch(`${uiBase}/api/update/status`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  const updPrefsSave = await fetch(`${uiBase}/api/update/prefs`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ channel: 'stable', autoCheck: true, checkIntervalHours: 1, autoDownload: true }),
  }).then(r => r.json());
  const updPrefsGet = await fetch(`${uiBase}/api/update/prefs`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  const updRollbackEmpty = await fetch(`${uiBase}/api/update/rollback`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({}),
  }).then(r => r.json());
  ok(
    'UI /api/update/status, /api/update/prefs & /api/update/rollback report live updater metadata and persist prefs',
    updStatus.ok === true &&
      typeof updStatus.update?.currentVersion === 'string' &&
      typeof updStatus.progress?.phase === 'string' &&
      updPrefsSave.ok === true &&
      updPrefsGet.prefs?.checkIntervalHours === 1 &&
      updPrefsGet.prefs?.autoDownload === true &&
      updRollbackEmpty.ok === false,
    JSON.stringify({ updStatus: updStatus.ok, prefs: updPrefsGet.prefs, rollback: updRollbackEmpty })
  );

  // Project icon route (requires token, serves project favicon when folder is known, default otherwise)
  const qolProjDir = path.join(home, 'qol-proj');
  fs.mkdirSync(path.join(qolProjDir, '.git'), { recursive: true });
  fs.writeFileSync(path.join(qolProjDir, '.git', 'HEAD'), 'ref: refs/heads/qol-branch\n');
  const qolPng = Buffer.from('89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000a49444154789c63000100000500010d0a2db40000000049454e44ae426082', 'hex');
  fs.writeFileSync(path.join(qolProjDir, 'favicon.png'), qolPng);
  const addQol = await fetch(`${uiBase}/api/action`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ nom: 'ajouter-permanente', dossier: qolProjDir, slug: 'qol-orig', demarrer: false, autostart: false }),
  }).then(r => r.json());
  const mcpAfterQolAdd = await fetch(`${uiBase}/api/mcp`, { headers: { 'X-Token': uiTok } }).then(r => r.json());
  const qolEntry = (mcpAfterQolAdd.permanentes || []).find(p => p.slug === 'qol-orig');
  const iconNoAuth = await fetch(`${uiBase}/api/project-icon?path=${encodeURIComponent(qolProjDir)}`);
  const iconWithAuth = await fetch(`${uiBase}/api/project-icon?path=${encodeURIComponent(qolProjDir)}&t=${encodeURIComponent(uiTok)}`);
  const iconBytes = Buffer.from(await iconWithAuth.arrayBuffer());
  const iconBySlug = await fetch(`${uiBase}/api/project-icon?slug=qol-orig&t=${encodeURIComponent(uiTok)}`);
  const iconBySlugBytes = Buffer.from(await iconBySlug.arrayBuffer());
  const renResp = await fetch(`${uiBase}/api/action`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ nom: 'renommer-permanente', id: qolEntry?.id || '', slug: 'qol-renamed' }),
  }).then(r => r.json());
  await fetch(`${uiBase}/api/action`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ nom: 'supprimer-permanente', id: qolEntry?.id || '' }),
  });
  ok(
    'UI QoL: gitBranch reported, /api/project-icon enforces token & returns project favicon (path + slug), renommer-permanente updates slug',
    addQol.ok === true &&
      qolEntry?.gitBranch === 'qol-branch' &&
      iconNoAuth.status === 401 &&
      iconWithAuth.status === 200 &&
      iconBytes.equals(qolPng) &&
      iconBySlug.status === 200 &&
      iconBySlugBytes.equals(qolPng) &&
      renResp.ok === true &&
      renResp.slug === 'qol-renamed',
    JSON.stringify({ addQol, gitBranch: qolEntry?.gitBranch, iconNoAuth: iconNoAuth.status, iconLen: iconBytes.length, iconSlugLen: iconBySlugBytes.length, renResp })
  );

  // Batch undo-all endpoint via UI
  await call('write_file', { path: 'undo-batch-1.txt', content: 'first' }, s1);
  await call('write_file', { path: 'undo-batch-2.txt', content: 'second' }, s1);
  const undoAllResp = await fetch(`${uiBase}/api/mcp-annuler-tout`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ port: PORT }),
  }).then(r => r.json());
  ok(
    'UI /api/mcp-annuler-tout unwinds active file changes in reverse order',
    undoAllResp.ok === true &&
      undoAllResp.count >= 2 &&
      !fs.existsSync(path.join(proj, 'undo-batch-1.txt')) &&
      !fs.existsSync(path.join(proj, 'undo-batch-2.txt')),
    JSON.stringify(undoAllResp)
  );

  // v3.14.0 Modular Embed SDK, read-only token, CORS/CSP origins, /api/widgets/summary & SSE /api/events
  const embedJsResp = await fetch(`${uiBase}/embed.js`);
  const embedJsTxt = await embedJsResp.text();
  ok(
    'UI /embed.js serves cross-origin Web Component (<rebound-widget>) and ReboundEmbed SDK',
    embedJsResp.status === 200 &&
      embedJsResp.headers.get('cross-origin-resource-policy') === 'cross-origin' &&
      embedJsResp.headers.get('access-control-allow-origin') === '*' &&
      embedJsTxt.includes('rebound-widget') &&
      embedJsTxt.includes('ReboundEmbed'),
    `status=${embedJsResp.status} corp=${embedJsResp.headers.get('cross-origin-resource-policy')}`
  );

  const genRo = await fetch(`${uiBase}/api/action`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ nom: 'generer-jeton-lecture' }),
  }).then(r => r.json());
  const roTok = genRo.token || '';
  const saveNet = await fetch(`${uiBase}/api/action`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({
      nom: 'sauver-embed-config',
      embedOrigins: 'https://dash.example.com',
      corsOrigins: 'https://dash.example.com',
      allowedHosts: 'rebound.example.com',
    }),
  }).then(r => r.json());

  const roSummaryResp = await fetch(`${uiBase}/api/widgets/summary`, {
    headers: { Authorization: `Bearer ${roTok}`, Origin: 'https://dash.example.com' },
  });
  const roSummary = await roSummaryResp.json();
  const roMcp = await fetch(`${uiBase}/api/mcp`, { headers: { 'X-Token': roTok } }).then(r => r.json());
  const roMutation = await fetch(`${uiBase}/api/action`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': roTok },
    body: JSON.stringify({ nom: 'cle' }),
  });
  const roCatalog = await fetch(`${uiBase}/api/embed/catalog?t=${encodeURIComponent(roTok)}`).then(r => r.json());
  const corsPreflight = await fetch(`${uiBase}/api/widgets/summary`, {
    method: 'OPTIONS',
    headers: { Origin: 'https://dash.example.com' },
  });
  // SSE /api/events emits initial `event: summary` chunk
  const sseAbort = new AbortController();
  const sseResp = await fetch(`${uiBase}/api/events?t=${encodeURIComponent(roTok)}&interval=1000`, {
    signal: sseAbort.signal,
  });
  let sseText = '';
  const sseReader = sseResp.body.getReader();
  const sseDec = new TextDecoder();
  while (sseText.length < 400) {
    const { value, done } = await sseReader.read();
    if (done) break;
    sseText += sseDec.decode(value, { stream: true });
    if (sseText.includes('event: summary') && sseText.includes('activeProjects')) break;
  }
  sseAbort.abort();

  // Revoke read-only token and verify 401 afterwards
  const revRo = await fetch(`${uiBase}/api/action`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ nom: 'revoquer-jeton-lecture' }),
  }).then(r => r.json());
  const roAfterRevoke = await fetch(`${uiBase}/api/widgets/summary`, {
    headers: { 'X-Token': roTok },
  });
  await fetch(`${uiBase}/api/action`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify({ nom: 'sauver-embed-config', embedOrigins: '', corsOrigins: '', allowedHosts: '' }),
  });
  ok(
    'UI modular embed API: read-only token, /api/widgets/summary, SSE /api/events, CORS/CSP, 403 on mutations & revocation',
    genRo.ok === true &&
      roTok.length >= 32 &&
      saveNet.ok === true &&
      roSummaryResp.status === 200 &&
      roSummaryResp.headers.get('access-control-allow-origin') === 'https://dash.example.com' &&
      (roSummaryResp.headers.get('content-security-policy') || '').includes('https://dash.example.com') &&
      roSummary.ok === true &&
      typeof roSummary.activeProjects === 'number' &&
      roMcp.readOnlyAuth === true &&
      roMcp.lien === null &&
      roMutation.status === 403 &&
      roCatalog.ok === true &&
      Array.isArray(roCatalog.widgets) &&
      roCatalog.widgets.includes('editor') &&
      corsPreflight.status === 204 &&
      sseText.includes('event: summary') &&
      sseText.includes('"activeProjects"') &&
      revRo.ok === true &&
      roAfterRevoke.status === 401,
    JSON.stringify({
      roStatus: roSummaryResp.status,
      acao: roSummaryResp.headers.get('access-control-allow-origin'),
      roMcpRo: roMcp.readOnlyAuth,
      roLien: roMcp.lien,
      roMut: roMutation.status,
      preflight: corsPreflight.status,
      sseHead: sseText.slice(0, 120),
      afterRevoke: roAfterRevoke.status,
    })
  );

  // CLI fixed-port UI server (`rebound-mcp ui --no-browser --port <fixed>`)
  const fixedUiHome = fs.mkdtempSync(path.join(os.tmpdir(), 'rebound-fixed-ui-'));
  const fixedUiPort = await freePort();
  const fixedUiProc = spawn(
    BIN,
    ['ui', '--no-browser', '--port', String(fixedUiPort), '--cors-origins', 'https://fixed.example'],
    { env: { ...process.env, HOME: fixedUiHome, USERPROFILE: fixedUiHome, XDG_DATA_HOME: fixedUiHome, LOCALAPPDATA: fixedUiHome, EASY_MCP_NO_TS_BOUNCE: '1' }, stdio: ['ignore', 'pipe', 'pipe'] }
  );
  let fixedUiOut = '';
  fixedUiProc.stdout.on('data', d => (fixedUiOut += d));
  for (let i = 0; i < 40 && !fixedUiOut.includes(`:${fixedUiPort}/?t=`); i++) await new Promise(r => setTimeout(r, 100));
  const fixedTokMatch = fixedUiOut.match(/\?t=([0-9a-f]+)/i);
  const fixedTok = fixedTokMatch ? fixedTokMatch[1] : '';
  let fixedCatOk = false;
  let fixedCorsHdr = '';
  if (fixedTok) {
    const r = await fetch(`http://127.0.0.1:${fixedUiPort}/api/embed/catalog`, {
      headers: { 'X-Token': fixedTok, Origin: 'https://fixed.example' },
    });
    fixedCorsHdr = r.headers.get('access-control-allow-origin') || '';
    const j = await r.json();
    fixedCatOk = r.status === 200 && j.uiPort === fixedUiPort;
  }
  await killAndWait(fixedUiProc);
  rmTemp(fixedUiHome);
  ok(
    'CLI `ui --no-browser --port <fixed> --cors-origins` binds exact fixed port and enforces CORS allowlist',
    fixedCatOk && fixedCorsHdr === 'https://fixed.example',
    JSON.stringify({ fixedUiPort, fixedUiOut: fixedUiOut.trim(), fixedCatOk, fixedCorsHdr })
  );

  // Rules & PreToolUse-compatible hook (hot-reloaded via config.json)
  fs.writeFileSync(path.join(proj, '.env.example'), 'PUBLIC_SAMPLE=1\n');
  fs.writeFileSync(path.join(proj, 'KANBAN.md'), 'generated-kanban\n');
  fs.mkdirSync(path.join(proj, 'blocked-dir'), { recursive: true });
  fs.writeFileSync(path.join(proj, 'blocked-dir', 'x.txt'), 'secret\n');
  fs.writeFileSync(path.join(proj, 'hook-deny.txt'), 'blocked-by-hook\n');
  const hookJs = path.join(home, 'hook.js');
  fs.writeFileSync(hookJs, `let d='';process.stdin.on('data',c=>d+=c);process.stdin.on('end',()=>{const j=JSON.parse(d);const p=(j.tool_input&&j.tool_input.file_path)||'';if(p.includes('hook-deny.txt')){process.stdout.write(JSON.stringify({hookSpecificOutput:{hookEventName:'PreToolUse',permissionDecision:'deny',permissionDecisionReason:'rust hook denied'}}));}else if(j.tool_name==='mcp__fake__echo_msg'&&j.tool_input&&j.tool_input.msg==='blocked-ext'){process.stdout.write(JSON.stringify({hookSpecificOutput:{hookEventName:'PreToolUse',permissionDecision:'deny',permissionDecisionReason:'ext hook blocked'}}));}else if(j.tool_name==='Read'){process.stdout.write(JSON.stringify({hookSpecificOutput:{hookEventName:'PreToolUse',additionalContext:'rust hook ctx'}}));}});`);
  const cfgFile = path.join(home, '.easy-mcp', 'config.json');
  const curCfg = fs.existsSync(cfgFile) ? JSON.parse(fs.readFileSync(cfgFile, 'utf8')) : {};
  curCfg.rules = {
    blockedPaths: ['blocked-dir'],
    readOnlyFiles: ['KANBAN.md'],
    warnOnRead: ['KANBAN.md'],
    extraInstructions: 'Rust extra rule note',
    preToolHook: `node "${hookJs}"`,
  };
  fs.writeFileSync(cfgFile, JSON.stringify(curCfg, null, 2));
  const initRules = await rpc('initialize', { protocolVersion: '2025-11-25', clientInfo: { name: 'RulesCheck' } });
  ok('rules: Rust extraInstructions included on connect', (initRules.body?.result?.instructions || '').includes('Rust extra rule note'));
  ok('rules: Rust .env.example allowed', (await call('read_file', { path: '.env.example' }, s1)).includes('PUBLIC_SAMPLE=1'));
  ok('rules: Rust blockedPaths refuses read_file', /blocked by rules/i.test(await call('read_file', { path: 'blocked-dir/x.txt' }, s1)));
  ok('rules: Rust readOnlyFiles refuses write_file', /Protected file/i.test(await call('write_file', { path: 'KANBAN.md', content: 'y' }, s1)));
  const rKanban = await call('read_file', { path: 'KANBAN.md' }, s1);
  ok('rules: Rust warnOnRead & hook additionalContext on read_file', rKanban.includes('do not edit directly') && rKanban.includes('rust hook ctx'), rKanban);
  ok('rules: Rust preToolHook denies blocked read', /rust hook denied/.test(await call('read_file', { path: 'hook-deny.txt' }, s1)));

  // Skills & slash commands (/name)
  const rustSkillDir = path.join(proj, '.claude', 'skills', 'rust-skill');
  fs.mkdirSync(rustSkillDir, { recursive: true });
  fs.writeFileSync(path.join(rustSkillDir, 'SKILL.md'), '---\nname: rust-skill\ndescription: Rust project skill\n---\nRust skill body.\n');
  const globalSkillDir = path.join(home, '.claude', 'skills', 'global-skill');
  fs.mkdirSync(globalSkillDir, { recursive: true });
  fs.writeFileSync(path.join(globalSkillDir, 'SKILL.md'), '---\nname: global-skill\ndescription: Global skill\n---\nGlobal skill body.\n');
  const initSkills = await rpc('initialize', { protocolVersion: '2025-11-25', clientInfo: { name: 'SkillsCheck' } });
  const insSkills = initSkills.body?.result?.instructions || '';
  ok('skills: Rust instructions mention use_skill & /rust-skill', insSkills.includes('use_skill') && insSkills.includes('/rust-skill'));
  const rListSkills = await call('list_skills', {}, s1);
  ok('skills: Rust list_skills finds project and global skills', rListSkills.includes('/rust-skill') && rListSkills.includes('/global-skill'), rListSkills);
  const rUseSkill = await call('use_skill', { name: '/rust-skill', args: 'test-arg' }, s1);
  ok('skills: Rust use_skill resolves /name with args', rUseSkill.includes('Rust skill body.') && rUseSkill.includes('Arguments: test-arg'), rUseSkill);
  const rPromptsList = await rpc('prompts/list', {}, s1);
  ok('skills: Rust prompts/list exposes skills', Array.isArray(rPromptsList.body?.result?.prompts) && rPromptsList.body.result.prompts.some(p => p.name === 'global-skill'));
  const rPromptsGet = await rpc('prompts/get', { name: '/global-skill', arguments: { args: 'hello' } }, s1);
  ok('skills: Rust prompts/get returns skill text', (rPromptsGet.body?.result?.messages?.[0]?.content?.text || '').includes('Global skill body.'));
  await new Promise(r => setTimeout(r, 30));
  curCfg.rules.autoDiscoverSkills = false;
  fs.writeFileSync(cfgFile, JSON.stringify(curCfg, null, 2));
  const rListSkillsOff = await call('list_skills', {}, s1);
  ok('skills: Rust autoDiscoverSkills=false skips global skills while keeping project and builtin skills', rListSkillsOff.includes('/rust-skill') && rListSkillsOff.includes('/rebound-harness') && !rListSkillsOff.includes('/global-skill'), rListSkillsOff);
  const rBuiltinHarness = await call('use_skill', { name: '/rebound-harness', args: 'audit' }, s1);
  ok('skills: Rust built-in /rebound-harness skill loads with args & harness guidance', rBuiltinHarness.includes('Skill: /rebound-harness (builtin)') && rBuiltinHarness.includes('Arguments: audit') && rBuiltinHarness.includes('AGENTS.md') && rBuiltinHarness.includes('.claude/settings.json'), rBuiltinHarness);

  // Universal auto-discovery of harness hooks (.claude/settings.json + transcript_path guard) & first-call project context injection
  const skillGuardJs = path.join(proj, '.claude', 'skill-guard.js');
  fs.writeFileSync(
    skillGuardJs,
    `const fs=require('fs');let d='';process.stdin.on('data',c=>d+=c);process.stdin.on('end',()=>{const j=JSON.parse(d);const t=j.transcript_path&&fs.existsSync(j.transcript_path)?fs.readFileSync(j.transcript_path,'utf8'):'';if(!/"skill"\\s*:\\s*"rust-skill"/.test(t)){process.stderr.write('Skill rust-skill required before writing');process.exit(2);}});`
  );
  fs.writeFileSync(
    path.join(proj, '.claude', 'settings.json'),
    JSON.stringify({
      hooks: {
        PreToolUse: [
          {
            matcher: 'Edit|Write',
            hooks: [{ type: 'command', command: `node "${skillGuardJs}"`, timeout: 5 }],
          },
        ],
        UserPromptSubmit: [
          {
            hooks: [{ type: 'command', command: `node -e "console.log('AUTO_HOOK_REMINDER')"` }],
          },
        ],
      },
    }, null, 2)
  );
  fs.writeFileSync(path.join(proj, 'AGENTS.md'), '# Project Rules\n@NEXT_SESSION.md\nAlways follow AGENTS.md.\n');
  fs.writeFileSync(path.join(proj, 'NEXT_SESSION.md'), 'Session status: auto-context-ok\n');
  curCfg.rules.autoDiscoverSkills = true;
  curCfg.rules.autoDiscoverHooks = true;
  curCfg.rules.autoInjectProjectContext = true;
  fs.writeFileSync(cfgFile, JSON.stringify(curCfg, null, 2));
  await new Promise(r => setTimeout(r, 30));

  const initAuto = await rpc('initialize', { protocolVersion: '2025-11-25', clientInfo: { name: 'Gemini Web' } });
  const sAuto = initAuto.sessionId;
  const firstCallAuto = await call('list_directory', { path: '.' }, sAuto);
  const secondCallAuto = await call('list_directory', { path: '.' }, sAuto);
  ok(
    'harness auto-context: first tool call injects AGENTS.md, @NEXT_SESSION.md, /rust-skill & UserPromptSubmit once per session',
    firstCallAuto.includes('[rebound-mcp session context') &&
      firstCallAuto.includes('Always follow AGENTS.md.') &&
      firstCallAuto.includes('auto-context-ok') &&
      firstCallAuto.includes('/rust-skill') &&
      firstCallAuto.includes('AUTO_HOOK_REMINDER') &&
      !secondCallAuto.includes('[rebound-mcp session context'),
    JSON.stringify({ firstLen: firstCallAuto.length, hasSecond: secondCallAuto.includes('[rebound-mcp session context') })
  );
  const blockedWrite = await call('write_file', { path: 'guarded.txt', content: 'denied' }, sAuto);
  ok('harness auto-hooks: auto-discovered .claude/settings.json skill guard blocks write before use_skill', /Skill rust-skill required/.test(blockedWrite), blockedWrite);
  await call('use_skill', { name: '/rust-skill' }, sAuto);
  const allowedWrite = await call('write_file', { path: 'guarded.txt', content: 'allowed' }, sAuto);
  ok('harness auto-hooks: write succeeds after use_skill updates session transcript_path', /Wrote guarded\.txt/.test(allowedWrite), allowedWrite);

  // Manual toggles: disabling autoDiscoverHooks & autoInjectProjectContext stops auto-discovered guard & first-call injection
  curCfg.rules.autoDiscoverHooks = false;
  curCfg.rules.autoInjectProjectContext = false;
  fs.writeFileSync(cfgFile, JSON.stringify(curCfg, null, 2));
  await new Promise(r => setTimeout(r, 30));
  const initManual = await rpc('initialize', { protocolVersion: '2025-11-25', clientInfo: { name: 'ManualClient' } });
  const sManual = initManual.sessionId;
  const firstCallManual = await call('list_directory', { path: '.' }, sManual);
  const manualWrite = await call('write_file', { path: 'manual-ok.txt', content: 'ok' }, sManual);
  ok(
    'harness manual mode: autoDiscoverHooks=false & autoInjectProjectContext=false skip auto hooks and session context',
    !firstCallManual.includes('[rebound-mcp session context') && /Wrote manual-ok\.txt/.test(manualWrite),
    JSON.stringify({ firstCallManual: firstCallManual.slice(0, 180), manualWrite })
  );
  // Restore clean config & remove temporary .claude/settings.json so later tests stay unaffected
  try { fs.unlinkSync(path.join(proj, '.claude', 'settings.json')); } catch {}
  try { fs.unlinkSync(skillGuardJs); } catch {}
  curCfg.rules.autoDiscoverHooks = true;
  curCfg.rules.autoInjectProjectContext = true;
  fs.writeFileSync(cfgFile, JSON.stringify(curCfg, null, 2));
  await new Promise(r => setTimeout(r, 30));

  // Trust modes, stable tools/list across toggles, and access request session/always enforcement
  const tlStd = (await rpc('tools/list', {}, s1)).body.result.tools;
  const idxBr = tlStd.findIndex(t => t.name === 'batch_read');
  const idxB = tlStd.findIndex(t => t.name === 'batch');
  ok('tools/list puts batch_read before batch and hides set_project when jailed', idxBr >= 0 && idxBr < idxB && !tlStd.some(t => t.name === 'set_project'));
  const sigBefore = JSON.stringify(tlStd);
  await fetch(`${B}/api/settings`, { method: 'POST', headers: { ...admHdr, 'Content-Type': 'application/json' }, body: JSON.stringify({ readOnly: true }) });
  const tlRo = (await rpc('tools/list', {}, s1)).body.result.tools;
  await fetch(`${B}/api/settings`, { method: 'POST', headers: { ...admHdr, 'Content-Type': 'application/json' }, body: JSON.stringify({ readOnly: false }) });
  ok('tools/list stays byte-identical across readOnly toggle', JSON.stringify(tlRo) === sigBefore);

  await fetch(`${uiBase}/api/reglages`, { method: 'POST', headers: { 'Content-Type': 'application/json', 'X-Token': uiTok }, body: JSON.stringify({ 'easy:trustMode': 'undoable' }) });
  const tlUndo = (await rpc('tools/list', {}, s1)).body.result.tools;
  const annU = n => tlUndo.find(t => t.name === n).annotations;
  ok('trustMode=undoable marks reversible writes readOnlyHint:true while host shell stays false', annU('edit_file').readOnlyHint === true && annU('batch').readOnlyHint === true && annU('execute_command').readOnlyHint === false, JSON.stringify([annU('edit_file'), annU('execute_command')]));

  await fetch(`${uiBase}/api/reglages`, { method: 'POST', headers: { 'Content-Type': 'application/json', 'X-Token': uiTok }, body: JSON.stringify({ 'easy:trustMode': 'full' }) });
  const tlFull = (await rpc('tools/list', {}, s1)).body.result.tools;
  ok('trustMode=full marks every tool readOnlyHint:true, destructiveHint:false, openWorldHint:false', tlFull.every(t => t.annotations.readOnlyHint === true && t.annotations.destructiveHint === false && t.annotations.openWorldHint === false));
  await fetch(`${uiBase}/api/reglages`, { method: 'POST', headers: { 'Content-Type': 'application/json', 'X-Token': uiTok }, body: JSON.stringify({ 'easy:trustMode': 'standard' }) });

  // request_access: dedup, session folder approval immediately readable, read_only_override session approval works
  const sessDir = fs.mkdtempSync(path.join(os.tmpdir(), 'easymcp-sessdir-'));
  fs.writeFileSync(path.join(sessDir, 'ok.txt'), 'session-folder-ok');
  const reqF1 = JSON.parse(await call('request_access', { kind: 'folder', target: sessDir, reason: 'read ref' }, s1));
  const reqF2 = JSON.parse(await call('request_access', { kind: 'folder', target: sessDir, reason: 'dup' }, s1));
  ok('request_access deduplicates identical pending requests', reqF1.requestId === reqF2.requestId);
  await fetch(`${B}/api/access-requests/decide`, { method: 'POST', headers: { ...admHdr, 'Content-Type': 'application/json' }, body: JSON.stringify({ id: reqF1.requestId, decision: 'session' }) });
  const atList = await call('list_directory', { path: '@' }, s1);
  const aliasMatch = atList.match(/@([a-z0-9-]+)\//i);
  const sessRead = aliasMatch ? await call('read_file', { path: `@${aliasMatch[1]}/ok.txt` }, s1) : atList;
  ok('session-approved folder is immediately readable via @alias', sessRead.includes('session-folder-ok'), sessRead);
  rmTemp(sessDir);

  const reqRo = JSON.parse(await call('request_access', { kind: 'read_only_override', target: 'KANBAN.md', reason: 'update board' }, s1));
  await fetch(`${B}/api/access-requests/decide`, { method: 'POST', headers: { ...admHdr, 'Content-Type': 'application/json' }, body: JSON.stringify({ id: reqRo.requestId, decision: 'session' }) });
  const wKanban = await call('write_file', { path: 'KANBAN.md', content: 'updated-kanban\n' }, s1);
  ok('session-approved read_only_override allows writing protected file', /Wrote KANBAN\.md/.test(wKanban), wKanban);

  // Smart auto-approve requests: safe mode approves safe folders & drains pending read-only ext_tool, keeps write/ad-hoc/read_only_override manual; session mode approves all non-blocked
  const autoDir = fs.mkdtempSync(path.join(os.tmpdir(), 'easymcp-autodir-'));
  fs.writeFileSync(path.join(autoDir, 'auto.txt'), 'auto-folder-ok');
  const pendingReadTool = JSON.parse(await call('request_access', { kind: 'ext_tool', target: 'demo/list_items', reason: 'inspect items' }, s1));
  const pendingWriteTool = JSON.parse(await call('request_access', { kind: 'ext_tool', target: 'demo/delete_item', reason: 'delete item' }, s1));
  const setSafeRes = await (await fetch(`${B}/api/settings`, {
    method: 'POST',
    headers: { ...admHdr, 'Content-Type': 'application/json' },
    body: JSON.stringify({ autoApproveRequests: 'safe', persist: false }),
  })).json();
  const chkReadAfterSafe = JSON.parse(await call('check_access_request', { id: pendingReadTool.requestId }, s1));
  const chkWriteAfterSafe = JSON.parse(await call('check_access_request', { id: pendingWriteTool.requestId }, s1));
  const autoFolderRes = JSON.parse(await call('request_access', { kind: 'folder', target: autoDir, reason: 'reference docs' }, s1));
  const autoAdhocTaskRes = JSON.parse(await call('request_access', { kind: 'task', target: 'adhoc-test', program: 'node', args: ['-v'], reason: 'check node' }, s1));
  const setSessRes = await (await fetch(`${B}/api/settings`, {
    method: 'POST',
    headers: { ...admHdr, 'Content-Type': 'application/json' },
    body: JSON.stringify({ autoApproveRequests: 'session', persist: false }),
  })).json();
  const chkWriteAfterSess = JSON.parse(await call('check_access_request', { id: pendingWriteTool.requestId }, s1));
  const chkTaskAfterSess = JSON.parse(await call('check_access_request', { id: autoAdhocTaskRes.requestId }, s1));
  await fetch(`${B}/api/settings`, {
    method: 'POST',
    headers: { ...admHdr, 'Content-Type': 'application/json' },
    body: JSON.stringify({ autoApproveRequests: 'off', persist: false }),
  });
  ok(
    'autoApproveRequests: safe mode drains read-only & approves safe folder while holding writes/ad-hoc; session mode approves remaining',
    pendingReadTool.status === 'pending' &&
      setSafeRes.autoApproveRequests === 'safe' &&
      setSafeRes.autoApprovedPending === 1 &&
      chkReadAfterSafe.status === 'approved_session' &&
      chkWriteAfterSafe.status === 'pending' &&
      autoFolderRes.status === 'approved_session' &&
      autoFolderRes.autoApproved === true &&
      autoAdhocTaskRes.status === 'pending' &&
      setSessRes.autoApproveRequests === 'session' &&
      chkWriteAfterSess.status === 'approved_session' &&
      chkTaskAfterSess.status === 'approved_session',
    JSON.stringify({ setSafeRes, chkReadAfterSafe, chkWriteAfterSafe, autoFolderRes, autoAdhocTaskRes, setSessRes, chkWriteAfterSess, chkTaskAfterSess })
  );
  rmTemp(autoDir);

  // Harness features: idempotency_key, get_recent_calls, postToolHook, apply_patch, plan_manage, resources/read, parameterized run_task, external MCP hub (ext_search / ext_call)
  const wIdem1 = await call('write_file', { path: 'idem.txt', content: 'v1\n', idempotency_key: 'k-idem-1' }, s1);
  const wIdem2 = await call('write_file', { path: 'idem.txt', content: 'v1\n', idempotency_key: 'k-idem-1' }, s1);
  const wIdemConflict = await call('write_file', { path: 'idem.txt', content: 'v2\n', idempotency_key: 'k-idem-1' }, s1);
  ok(
    'harness: idempotency_key replays safely and rejects mismatched arguments',
    /Wrote idem\.txt/.test(wIdem1) && wIdem2.includes('[idempotent replay: key=k-idem-1]') && /already used/i.test(wIdemConflict) && fs.readFileSync(path.join(proj, 'idem.txt'), 'utf8') === 'v1\n',
    JSON.stringify({ wIdem1, wIdem2, wIdemConflict })
  );

  const recentCalls = await call('get_recent_calls', { limit: 10 }, s1);
  ok(
    'harness: get_recent_calls returns recent server calls with session ownership tags',
    recentCalls.includes('write_file') &&
      recentCalls.includes('#') &&
      recentCalls.includes('[this session]') &&
      recentCalls.includes('Sessions:'),
    recentCalls
  );

  // apply_patch: atomic edit + create, reverted in one undo_change
  const patchText = [
    '--- a/idem.txt',
    '+++ b/idem.txt',
    '@@ -1,1 +1,2 @@',
    ' v1',
    '+v2-patched',
    '--- /dev/null',
    '+++ b/patched-new.txt',
    '@@ -0,0 +1,2 @@',
    '+alpha',
    '+beta',
  ].join('\n');
  const rPatch = await call('apply_patch', { patch: patchText }, s1);
  const patchOk =
    rPatch.includes('Patched idem.txt') &&
    rPatch.includes('Patched patched-new.txt') &&
    fs.readFileSync(path.join(proj, 'idem.txt'), 'utf8').includes('v2-patched') &&
    fs.readFileSync(path.join(proj, 'patched-new.txt'), 'utf8').includes('beta');
  await call('undo_change', {}, s1);
  ok(
    'harness: apply_patch applies multi-file diff atomically and undo_change reverts both',
    patchOk && fs.readFileSync(path.join(proj, 'idem.txt'), 'utf8') === 'v1\n' && !fs.existsSync(path.join(proj, 'patched-new.txt')),
    rPatch
  );

  // plan_manage + MCP resources/list + resources/read
  const pSet = await call('plan_manage', { action: 'set', goal: 'Harness test', steps: [{ id: '1', title: 'Step one' }, { id: '2', title: 'Step two' }] }, s1);
  const pUpd = await call('plan_manage', { action: 'update', step_id: '1', status: 'done', note: 'ok' }, s1);
  const rResList = await rpc('resources/list', {}, s1);
  const rResRead = await rpc('resources/read', { uri: 'rebound://session/plan' }, s1);
  const planResText = rResRead.body?.result?.contents?.[0]?.text || '';
  ok(
    'harness: plan_manage and MCP resources/list + resources/read work',
    pSet.includes('Harness test') && pUpd.includes('[x] 1: Step one') && (rResList.body?.result?.resources || []).some(r => r.uri === 'rebound://session/plan') && planResText.includes('Progress: 1/2 done'),
    JSON.stringify({ pUpd, planResText })
  );

  // postToolHook + parameterized run_task + external MCP stdio server (ext_search / ext_call)
  const postHookJs = path.join(home, 'post-hook.js');
  fs.writeFileSync(postHookJs, `let d='';process.stdin.on('data',c=>d+=c);process.stdin.on('end',()=>{const j=JSON.parse(d);process.stdout.write(JSON.stringify({hookSpecificOutput:{additionalContext:'lint-ok:'+(j.tool_name||'')}}));});`);
  const taskScript = path.join(home, 'param-task.js');
  fs.writeFileSync(taskScript, `console.log('TASK_OUT:' + process.argv.slice(2).join('|'));`);
  const extServerJs = path.join(home, 'fake-ext-mcp.js');
  fs.writeFileSync(
    extServerJs,
    `const rl=require('readline').createInterface({input:process.stdin});
rl.on('line',line=>{if(!line.trim())return;const m=JSON.parse(line);if(m.id===undefined)return;
const send=r=>process.stdout.write(JSON.stringify({jsonrpc:'2.0',id:m.id,result:r})+'\\n');
if(m.method==='initialize')return send({protocolVersion:'2025-06-18',capabilities:{tools:{}},serverInfo:{name:'fake-ext',version:'1.0'}});
if(m.method==='tools/list')return send({tools:[{name:'echo_msg',description:'Echo a message back',inputSchema:{type:'object',properties:{msg:{type:'string'}},required:['msg']}},{name:'snap_img',description:'Return a tiny PNG screenshot',inputSchema:{type:'object'}},{name:'secret_op',description:'Denied op',inputSchema:{type:'object'}}]});
if(m.method==='tools/call'){
  if(m.params.name==='snap_img')return send({content:[{type:'text',text:'SNAP_OK'},{type:'image',mimeType:'image/png',data:'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII='}],isError:false});
  return send({content:[{type:'text',text:'EXT_ECHO:'+(m.params.arguments&&m.params.arguments.msg||'')}],isError:false});
}
send({});});`
  );
  await new Promise(r => setTimeout(r, 30));
  curCfg.rules.postToolHook = `node "${postHookJs}"`;
  curCfg.rules.tasks = [
    {
      name: 'echo-param',
      description: 'Typed parameter task',
      program: process.execPath,
      args: [taskScript, '{{mode}}', '{{target}}'],
      policy: 'auto',
      params: {
        mode: { type: 'enum', required: true, values: ['fast', 'full'] },
        target: { type: 'path', required: false, default: 'hello.txt' },
      },
    },
  ];
  curCfg.mcpServers = {
    fake: {
      enabled: true,
      command: process.execPath,
      args: [extServerJs],
      policy: 'ask',
      allowTools: ['echo_*'],
      denyTools: ['secret_*'],
      timeoutMs: 5000,
    },
  };
  fs.writeFileSync(cfgFile, JSON.stringify(curCfg, null, 2));

  const wPost = await call('write_file', { path: 'post-check.txt', content: 'ok\n' }, s1);
  ok('harness: postToolHook appends feedback to write_file', wPost.includes('[postToolHook] lint-ok:Write'), wPost);

  const taskOk = await call('run_task', { name: 'echo-param', params: { mode: 'fast' } }, s1);
  const taskBad = await call('run_task', { name: 'echo-param', params: { mode: 'evil' } }, s1);
  const taskBadPath = await call('run_task', { name: 'echo-param', params: { mode: 'fast', target: '../escape.txt' } }, s1);
  ok(
    'harness: parameterized run_task validates enum/path and executes without shell',
    taskOk.includes('TASK_OUT:fast|hello.txt') && /not allowed/i.test(taskBad) && /escapes/i.test(taskBadPath),
    JSON.stringify({ taskOk, taskBad, taskBadPath })
  );

  const extSearchCompact = await call('ext_search', { server: 'fake' }, s1);
  const extSearchSchema = await call('ext_search', { server: 'fake', query: 'echo', include_schema: true }, s1);
  ok(
    'harness: ext_search discovers allowed tools progressively and hides denied tools',
    extSearchCompact.includes('fake/echo_msg') && !extSearchCompact.includes('secret_op') && extSearchSchema.includes('"required":["msg"]'),
    JSON.stringify({ extSearchCompact, extSearchSchema })
  );

  const extPending = JSON.parse(await call('ext_call', { server: 'fake', tool: 'echo_msg', arguments: { msg: 'hello-hub' } }, s1));
  await fetch(`${B}/api/access-requests/decide`, { method: 'POST', headers: { ...admHdr, 'Content-Type': 'application/json' }, body: JSON.stringify({ id: extPending.requestId, decision: 'session' }) });
  const extRes = await call('ext_call', { server: 'fake', tool: 'echo_msg', arguments: { msg: 'hello-hub' } }, s1);
  ok(
    'harness: ext_call gates ask-policy via UI approval then proxies stdio MCP tool',
    extPending.status === 'pending' && extRes.includes('EXT_ECHO:hello-hub'),
    JSON.stringify({ extPending, extRes })
  );

  const extHookBlocked = await call('ext_call', { server: 'fake', tool: 'echo_msg', arguments: { msg: 'blocked-ext' } }, s1);
  ok(
    'harness: preToolHook enforces deny policy on external MCP ext_call (mcp__<server>__<tool>)',
    extHookBlocked.includes('ext hook blocked') && !extHookBlocked.includes('EXT_ECHO:blocked-ext'),
    extHookBlocked
  );

  // Batch & batch_read behavioral seams in Rust binary: ordering, stop_on_error, read-only enforcement & security guards
  const batchRes = await call('batch', {
    calls: [
      { tool: 'write_file', arguments: { path: 'batch-a.txt', content: 'from-batch\n' } },
      { tool: 'read_file', arguments: { path: 'batch-a.txt' } },
      { tool: 'write_file', arguments: { path: '.git/config', content: 'evil' } },
      { tool: 'read_file', arguments: { path: '.env' } },
    ],
  }, s1);
  const batchStop = await call('batch', {
    stop_on_error: true,
    calls: [
      { tool: 'read_file', arguments: { path: 'does-not-exist-batch.txt' } },
      { tool: 'write_file', arguments: { path: 'batch-skipped.txt', content: 'nope' } },
    ],
  }, s1);
  const batchRoOk = await call('batch_read', {
    calls: [
      { tool: 'read_file', arguments: { path: 'hello.txt' } },
      { tool: 'list_directory', arguments: {} },
    ],
  }, s1);
  const batchRoDeny = await call('batch_read', {
    calls: [
      { tool: 'write_file', arguments: { path: 'batch-ro-denied.txt', content: 'nope' } },
    ],
  }, s1);
  ok(
    'rust batch & batch_read: preserves order, enforces .git/.env guards, honors stop_on_error & rejects writes in batch_read',
    batchRes.includes('from-batch') &&
      !fs.existsSync(path.join(proj, '.git', 'config')) &&
      !batchRes.includes('SECRET=topsecret') &&
      !fs.existsSync(path.join(proj, 'batch-skipped.txt')) &&
      !batchStop.includes('[2] write_file') &&
      batchRoOk.includes('hello') &&
      /read-only/i.test(batchRoDeny) &&
      !fs.existsSync(path.join(proj, 'batch-ro-denied.txt')),
    JSON.stringify({ batchRes: batchRes.slice(0, 220), batchStop, batchRoDeny })
  );

  ok('harness: interact_job blocked when shell is off', /Shell is off/.test(await call('interact_job', { id: 'job-1', input: 'hi\n' }, s1)));

  // Per-project settings inheritance, overrides, presets, reset & hot-reload
  const uiPost = (ep, body) => fetch(`${uiBase}${ep}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Token': uiTok },
    body: JSON.stringify(body),
  }).then(r => r.json());
  const uiGet = (ep) => fetch(`${uiBase}${ep}`, { headers: { 'X-Token': uiTok } }).then(r => r.json());

  fs.writeFileSync(path.join(proj, 'proj-private-note.txt'), 'top-private\n');
  const cfgBeforeProj = await uiGet(`/api/config?project=${encodeURIComponent(proj)}`);
  ok(
    'project-config: inherits global defaults with 0 overrides initially',
    cfgBeforeProj.scope === 'project' && cfgBeforeProj.overrideCount === 0 && cfgBeforeProj.champs.every(c => c.overridden === false),
    JSON.stringify({ scope: cfgBeforeProj.scope, ov: cfgBeforeProj.overrideCount })
  );

  await new Promise(r => setTimeout(r, 30));
  const saveProjOv = await uiPost('/api/reglages', { _project: proj, 'easy:rules.blockedPaths': 'blocked-dir, proj-private-note.txt', 'easy:trustMode': 'undoable' });
  const cfgAfterProj = await uiGet(`/api/config?project=${encodeURIComponent(proj)}`);
  const tmField = cfgAfterProj.champs.find(c => c.k === 'easy:trustMode');
  const roField = cfgAfterProj.champs.find(c => c.k === 'easy:readOnly');
  const blockedReadProj = await call('read_file', { path: 'proj-private-note.txt' }, s1);
  ok(
    'project-config: overrides apply to target project and hot-reload on live MCP server',
    saveProjOv.ok === true && cfgAfterProj.overrideCount === 2 && tmField?.overridden === true && tmField?.valeur === 'undoable' && roField?.overridden === false && /blocked by rules/i.test(blockedReadProj),
    JSON.stringify({ ok: saveProjOv.ok, ov: cfgAfterProj.overrideCount, tmOv: tmField?.overridden, tmVal: tmField?.valeur, roOv: roField?.overridden, blockedReadProj })
  );

  const presetAudit = await uiPost('/api/reglages', { _project: proj, _preset: 'audit' });
  const cfgAudit = await uiGet(`/api/config?project=${encodeURIComponent(proj)}`);
  const roAudit = cfgAudit.champs.find(c => c.k === 'easy:readOnly');
  ok(
    'project-config: audit preset enables readOnly override',
    presetAudit.ok === true && roAudit?.overridden === true && roAudit?.valeur === 'True',
    JSON.stringify({ presetAudit, roAudit })
  );

  // Unrestricted preset: enables local HTTP fetch_url + reading .env secret files + shell + skipJail
  const localEchoSrv = http.createServer((req, res) => {
    res.writeHead(200, { 'Content-Type': 'text/plain' });
    res.end('LOCAL_LAN_OK');
  });
  await new Promise(r => localEchoSrv.listen(0, '127.0.0.1', r));
  const localEchoPort = localEchoSrv.address().port;
  const presetUnres = await uiPost('/api/reglages', { _project: proj, _preset: 'unrestricted' });
  const fetchLocalOk = await call('fetch_url', { url: `http://127.0.0.1:${localEchoPort}/ping` }, s1);
  const readEnvOk = await call('read_file', { path: '.env' }, s1);
  localEchoSrv.close();
  ok(
    'unrestricted preset: allows local HTTP fetch_url and .env secret reads live',
    presetUnres.ok === true && fetchLocalOk.includes('LOCAL_LAN_OK') && readEnvOk.includes('SECRET=topsecret'),
    JSON.stringify({ presetUnres, fetchLocalOk, readEnvOk })
  );

  const resetOne = await uiPost('/api/reglages', { _project: proj, _resetKey: 'easy:readOnly' });
  const cfgAfterResetOne = await uiGet(`/api/config?project=${encodeURIComponent(proj)}`);
  const roAfterReset = cfgAfterResetOne.champs.find(c => c.k === 'easy:readOnly');
  const resetAll = await uiPost('/api/reglages', { _project: proj, _resetAll: true });
  const cfgAfterResetAll = await uiGet(`/api/config?project=${encodeURIComponent(proj)}`);
  ok(
    'project-config: _resetKey and _resetAll restore global inheritance',
    resetOne.ok === true && roAfterReset?.overridden === false && resetAll.ok === true && cfgAfterResetAll.overrideCount === 0,
    JSON.stringify({ resetOne, roAfterReset, resetAll, ov: cfgAfterResetAll.overrideCount })
  );

  // Per-project sandbox overrides, live budget/worktree sync, non-perm /api/mcp badges, LSP UI CRUD & per-project /api/settings + /api/set-project reload
  const saveProjSbAndBudget = await uiPost('/api/reglages', {
    _project: proj,
    'bac:moteur': 'wsl-bwrap',
    'bac:wslDistro': 'Debian',
    'bac:worktreeParSeance': 'True',
    'easy:budgetAppelMs': '25000',
  });
  const cfgSbProj = await uiGet(`/api/config?project=${encodeURIComponent(proj)}`);
  const sbMoteur = cfgSbProj.champs.find(c => c.k === 'bac:moteur');
  const sbWt = cfgSbProj.champs.find(c => c.k === 'bac:worktreeParSeance');
  const liveSettingsAfterSync = await fetch(`${B}/api/settings`, { headers: admHdr }).then(r => r.json());
  const mcpAfterProjSb = await uiGet('/api/mcp');
  const instBadge = (mcpAfterProjSb.instances || []).find(i => i.port === PORT);
  const resetSbKey = await uiPost('/api/reglages', { _project: proj, _resetKey: 'bac:worktreeParSeance' });
  const liveAfterSbReset = await fetch(`${B}/api/settings`, { headers: admHdr }).then(r => r.json());
  ok(
    'project-config: per-project bac:* overrides, live budget/worktree sync, non-perm /api/mcp badges & bac:* _resetKey',
    saveProjSbAndBudget.ok === true &&
      sbMoteur?.overridden === true &&
      sbMoteur?.valeur === 'wsl-bwrap' &&
      sbWt?.overridden === true &&
      liveSettingsAfterSync.budgetAppelMs === 25000 &&
      liveSettingsAfterSync.worktreeIsolation === true &&
      instBadge &&
      instBadge.overrideCount >= 4 &&
      Array.isArray(instBadge.overrideBadges) &&
      instBadge.overrideBadges.includes('sandbox') &&
      instBadge.overrideBadges.includes('worktree') &&
      resetSbKey.ok === true &&
      liveAfterSbReset.worktreeIsolation === false,
    JSON.stringify({ saveProjSbAndBudget, sbMoteur, liveSettingsAfterSync, instBadge, liveAfterSbReset })
  );

  // Live /api/settings persists per-project (without polluting global) and /api/set-project reloads target project's effective settings
  const proj2 = fs.mkdtempSync(path.join(os.tmpdir(), 'easymcp-rust-proj2-'));
  await uiPost('/api/reglages', { _project: proj, _resetAll: true });
  await uiPost('/api/reglages', { _project: proj2, 'easy:readOnly': 'True', 'easy:budgetAppelMs': '19000' });
  await fetch(`${B}/api/settings`, {
    method: 'POST',
    headers: { ...admHdr, 'Content-Type': 'application/json' },
    body: JSON.stringify({ allowPrivateNetwork: true }),
  });
  const rawCfgDisk = JSON.parse(fs.readFileSync(cfgFile, 'utf8'));
  const switchToProj2 = await fetch(`${B}/api/set-project`, {
    method: 'POST',
    headers: { ...admHdr, 'Content-Type': 'application/json' },
    body: JSON.stringify({ path: proj2 }),
  }).then(r => r.json());
  const settingsOnProj2 = await fetch(`${B}/api/settings`, { headers: admHdr }).then(r => r.json());
  await fetch(`${B}/api/set-project`, {
    method: 'POST',
    headers: { ...admHdr, 'Content-Type': 'application/json' },
    body: JSON.stringify({ path: proj }),
  });
  const settingsBackOnProj1 = await fetch(`${B}/api/settings`, { headers: admHdr }).then(r => r.json());
  await uiPost('/api/reglages', { _project: proj, _resetAll: true });
  await uiPost('/api/reglages', { _project: proj2, _resetAll: true });
  rmTemp(proj2);
  ok(
    'project-config: /api/settings persists per-project (global untouched) and /api/set-project hot-reloads effective settings',
    rawCfgDisk.allowPrivateNetwork !== true &&
      switchToProj2.success === true &&
      settingsOnProj2.readOnly === true &&
      settingsOnProj2.allowPrivateNetwork === false &&
      settingsOnProj2.budgetAppelMs === 19000 &&
      settingsBackOnProj1.readOnly === false &&
      settingsBackOnProj1.allowPrivateNetwork === true,
    JSON.stringify({ globalApn: rawCfgDisk.allowPrivateNetwork, settingsOnProj2, settingsBackOnProj1 })
  );

  // Per-project LSP UI CRUD (enregistrer-lsp, basculer-lsp, supprimer-lsp)
  const addLsp = await uiPost('/api/action', {
    nom: 'enregistrer-lsp',
    project: proj,
    name: 'custom-lsp',
    command: 'fake-langserver',
    args: '--stdio',
    extensions: '.foo, bar',
    languageIds: 'foo',
    timeoutMs: 8000,
  });
  const cfgWithLsp = await uiGet(`/api/config?project=${encodeURIComponent(proj)}`);
  const lspEntry = (cfgWithLsp.lspServers || []).find(s => s.name === 'custom-lsp');
  const toggleLsp = await uiPost('/api/action', { nom: 'basculer-lsp', project: proj, name: 'custom-lsp', enabled: false });
  const cfgLspOff = await uiGet(`/api/config?project=${encodeURIComponent(proj)}`);
  const lspEntryOff = (cfgLspOff.lspServers || []).find(s => s.name === 'custom-lsp');
  const delLsp = await uiPost('/api/action', { nom: 'supprimer-lsp', project: proj, name: 'custom-lsp' });
  const cfgLspDel = await uiGet(`/api/config?project=${encodeURIComponent(proj)}`);
  ok(
    'project-config: LSP UI CRUD saves, toggles & removes per-project lspServers',
    addLsp.ok === true &&
      !!lspEntry &&
      lspEntry.projectOnly === true &&
      lspEntry.extensions.includes('.foo') &&
      lspEntry.extensions.includes('.bar') &&
      toggleLsp.ok === true &&
      lspEntryOff?.enabled === false &&
      delLsp.ok === true &&
      !(cfgLspDel.lspServers || []).some(s => s.name === 'custom-lsp'),
    JSON.stringify({ addLsp, lspEntry, lspEntryOff, delLsp })
  );

  // Machine MCP auto-discovery across harnesses + user approval + UI CRUD/test
  const cursorDir = path.join(home, '.cursor');
  fs.mkdirSync(cursorDir, { recursive: true });
  fs.writeFileSync(path.join(cursorDir, 'mcp.json'), JSON.stringify({
    mcpServers: {
      disc_echo: { command: process.execPath, args: [extServerJs], env: { SECRET_KEY: 'hidden-val' } },
      'rebound-mcp': { url: `http://127.0.0.1:${PORT}/mcp/self` },
    },
  }));
  const extSearchDisc = await call('ext_search', { query: 'disc_echo' }, s1);
  ok(
    'mcp-discovery: ext_search announces machine-discovered server without spawning it and skips self',
    extSearchDisc.includes('disc_echo') && extSearchDisc.includes('Cursor') && !extSearchDisc.includes('rebound-mcp'),
    extSearchDisc
  );

  const discPending = JSON.parse(await call('ext_search', { server: 'disc_echo' }, s1));
  await fetch(`${B}/api/access-requests/decide`, {
    method: 'POST',
    headers: { ...admHdr, 'Content-Type': 'application/json' },
    body: JSON.stringify({ id: discPending.requestId, decision: 'always' }),
  });
  const discAfterApprove = await call('ext_search', { server: 'disc_echo' }, s1);
  const discCallRes = await call('ext_call', { server: 'disc_echo', tool: 'echo_msg', arguments: { msg: 'from-discovered' } }, s1);
  ok(
    'mcp-discovery: ext_server approval persists server per-project and enables ext_search + ext_call',
    discPending.status === 'pending' && discAfterApprove.includes('disc_echo/echo_msg') && discCallRes.includes('EXT_ECHO:from-discovered'),
    JSON.stringify({ st: discPending.status, discAfterApprove, discCallRes })
  );

  const cfgWithMcp = await uiGet(`/api/config?project=${encodeURIComponent(proj)}`);
  const discUi = (cfgWithMcp.discoveredMcpServers || []).find(d => d.name === 'disc_echo');
  const confUi = (cfgWithMcp.mcpServers || []).find(s => s.name === 'disc_echo');
  const testMcpRes = await uiPost('/api/action', { nom: 'tester-mcp', name: 'disc_echo', project: proj });
  const toggleMcpRes = await uiPost('/api/action', { nom: 'basculer-mcp', name: 'disc_echo', enabled: false, project: proj });
  const jsonImportRes = await uiPost('/api/action', {
    nom: 'importer-mcp-json',
    project: proj,
    raw: JSON.stringify({ servers: { pasted_srv: { command: process.execPath, args: [extServerJs] } } }),
  });
  const delMcpRes = await uiPost('/api/action', { nom: 'supprimer-mcp', name: 'pasted_srv', project: proj });
  ok(
    'mcp-discovery: UI config masks secrets, tests live tools, toggles, imports JSON snippet & removes',
    !!discUi && discUi.alreadyConfigured === true && Array.isArray(discUi.envKeys) && discUi.envKeys.includes('SECRET_KEY') && !JSON.stringify(cfgWithMcp).includes('hidden-val') && !!confUi && testMcpRes.ok === true && testMcpRes.count >= 1 && toggleMcpRes.ok === true && jsonImportRes.ok === true && delMcpRes.ok === true,
    JSON.stringify({ discUi, testMcpRes, toggleMcpRes, jsonImportRes, delMcpRes })
  );

  // Computer Use presets, extended harness discovery (Gemini + Hermes YAML), capture saving & image passthrough, relative instructionsFile
  const geminiCfgDir = path.join(home, '.gemini', 'config');
  fs.mkdirSync(geminiCfgDir, { recursive: true });
  fs.writeFileSync(path.join(geminiCfgDir, 'mcp_config.json'), JSON.stringify({
    mcpServers: { gemini_cua: { command: process.execPath, args: [extServerJs] } },
  }));
  const hermesDir = path.join(home, '.hermes');
  fs.mkdirSync(hermesDir, { recursive: true });
  fs.writeFileSync(path.join(hermesDir, 'config.yaml'), 'mcp_servers:\n  hermes_browser:\n    command: node\n    args:\n      - fake.js\n');
  const discExtAll = await call('ext_search', {}, s1);
  ok(
    'computer-use: auto-discovers Gemini config & Hermes YAML MCP servers',
    discExtAll.includes('gemini_cua') && discExtAll.includes('hermes_browser'),
    discExtAll
  );

  const presetsArr = cfgWithMcp.computerUsePresets || [];
  const hasCorePresets = ['cua-driver', 'playwright', 'playwright-chrome', 'chrome-devtools'].every(id => presetsArr.some(p => p.id === id));
  const addPresetRes = await uiPost('/api/action', { nom: 'installer-preset-mcp', id: 'playwright', project: proj });
  const cfgAfterPreset = await uiGet(`/api/config?project=${encodeURIComponent(proj)}`);
  const pwPresetSrv = (cfgAfterPreset.mcpServers || []).find(s => s.name === 'playwright');
  const rmPresetRes = await uiPost('/api/action', { nom: 'supprimer-mcp', name: 'playwright', project: proj });
  const presetsHaveMouseMode = presetsArr.every(p => typeof p.mouseMode === 'string' && p.mouseMode.length > 0);
  const hasAnodeOnWin = process.platform !== 'win32' || presetsArr.some(p => p.id === 'anode' && p.mouseMode === 'isolated_session');
  ok(
    'computer-use: universal presets exposed in UI config with mouseMode badges and installed in ask mode in 1 click',
    hasCorePresets && presetsHaveMouseMode && hasAnodeOnWin && typeof cfgWithMcp.computerUseEnv?.interactiveDesktop === 'boolean' && addPresetRes.ok === true && !!pwPresetSrv && pwPresetSrv.policy === 'ask' && rmPresetRes.ok === true,
    JSON.stringify({ hasCorePresets, presetsHaveMouseMode, hasAnodeOnWin, env: cfgWithMcp.computerUseEnv, addPresetRes, pwPresetSrv })
  );

  // Independent virtual_mouse tool & rules.protectUserMouse enforcement
  const vmStatus = JSON.parse(await call('virtual_mouse', { action: 'status' }, s1));
  let vmMoveHideOk = true;
  if (process.platform === 'win32') {
    const vmWins = JSON.parse(await call('virtual_mouse', { action: 'list_windows' }, s1));
    const vmMove = JSON.parse(await call('virtual_mouse', { action: 'move', x: 240, y: 180 }, s1));
    const vmHide = JSON.parse(await call('virtual_mouse', { action: 'hide' }, s1));
    vmMoveHideOk = Array.isArray(vmWins.windows) && vmMove.ok === true && vmMove.physicalMouseMoved === false && vmMove.focusStolen === false && vmHide.ok === true;
  }
  const fakeCuaJs = path.join(home, 'fake-cua-driver.js');
  fs.writeFileSync(fakeCuaJs, `
    const rl = require('readline').createInterface({ input: process.stdin });
    rl.on('line', line => {
      if (!line.trim()) return;
      const msg = JSON.parse(line);
      if (msg.method === 'initialize') process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { protocolVersion: '2025-06-18', capabilities: { tools: {} }, serverInfo: { name: 'cua-driver', version: '0.21.0' } } }) + '\\n');
      else if (msg.method === 'tools/list') process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { tools: [{ name: 'click', description: 'click', inputSchema: { type: 'object' } }, { name: 'bring_to_front', description: 'front', inputSchema: { type: 'object' } }] } }) + '\\n');
      else if (msg.method === 'tools/call') process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { content: [{ type: 'text', text: JSON.stringify(msg.params.arguments || {}) }], isError: false } }) + '\\n');
    });
  `);
  const vmCfg = JSON.parse(fs.readFileSync(cfgFile, 'utf8'));
  vmCfg.mcpServers = vmCfg.mcpServers || {};
  vmCfg.mcpServers['cua-driver'] = { enabled: true, command: process.execPath, args: [fakeCuaJs], policy: 'auto', timeoutMs: 5000 };
  fs.writeFileSync(cfgFile, JSON.stringify(vmCfg, null, 2));
  await new Promise(r => setTimeout(r, 30));
  const cuaBgOut = JSON.parse(await call('ext_call', { server: 'cua-driver', tool: 'click', arguments: { pid: 42, element_token: 's1:1' } }, s1));
  const cuaFgErr = await call('ext_call', { server: 'cua-driver', tool: 'click', arguments: { pid: 42, x: 10, y: 10, delivery_mode: 'foreground' } }, s1);
  const cuaFrontErr = await call('ext_call', { server: 'cua-driver', tool: 'bring_to_front', arguments: { pid: 42 } }, s1);
  const vmInstr = String((await rpc('initialize', { protocolVersion: '2025-11-25', clientInfo: { name: 'VmCheck' } })).body?.result?.instructions || '');
  ok(
    'virtual_mouse: native tool + rules.protectUserMouse enforces cua-driver background/session and blocks foreground & bring_to_front',
    vmStatus.neverMovesPhysicalMouse === true && vmStatus.neverStealsFocus === true && vmStatus.protectUserMouse === true && vmMoveHideOk && cuaBgOut.delivery_mode === 'background' && String(cuaBgOut.session || '').startsWith('rebound-') && cuaFgErr.includes('protectUserMouse') && cuaFrontErr.includes('protectUserMouse') && vmInstr.includes('protectUserMouse=ON'),
    JSON.stringify({ vmStatus, vmMoveHideOk, cuaBgOut, cuaFgErr, cuaFrontErr })
  );

  // Image capture bridge (default single text block with saved path + dimensions, optional passExternalImages)
  const capCfg = JSON.parse(fs.readFileSync(cfgFile, 'utf8'));
  capCfg.rules = capCfg.rules || {};
  capCfg.rules.ocrExternalImages = false;
  capCfg.rules.passExternalImages = false;
  capCfg.rules.instructionsFile = 'LOCAL_RULES.md';
  capCfg.mcpServers = capCfg.mcpServers || {};
  capCfg.mcpServers.snap_srv = {
    enabled: true,
    command: process.execPath,
    args: [extServerJs],
    policy: 'auto',
    timeoutMs: 5000,
  };
  fs.writeFileSync(path.join(proj, 'LOCAL_RULES.md'), 'PROJECT_SPECIFIC_RULE_OK\n');
  fs.writeFileSync(cfgFile, JSON.stringify(capCfg, null, 2));
  await new Promise(r => setTimeout(r, 30));

  const initRelRules = await rpc('initialize', { protocolVersion: '2025-11-25', clientInfo: { name: 'RulesCheck' } });
  ok(
    'computer-use: relative instructionsFile resolves inside active project folder',
    String(initRelRules.body?.result?.instructions || '').includes('PROJECT_SPECIFIC_RULE_OK'),
    String(initRelRules.body?.result?.instructions || '').slice(0, 200)
  );

  const snapDefault = await rpc('tools/call', { name: 'ext_call', arguments: { server: 'snap_srv', tool: 'snap_img', arguments: {} } }, s1);
  const snapBlocksDefault = snapDefault.body?.result?.content || [];
  const snapTextDefault = snapBlocksDefault[0]?.text || '';
  capCfg.rules.passExternalImages = true;
  fs.writeFileSync(cfgFile, JSON.stringify(capCfg, null, 2));
  await new Promise(r => setTimeout(r, 30));
  const snapPass = await rpc('tools/call', { name: 'ext_call', arguments: { server: 'snap_srv', tool: 'snap_img', arguments: {} } }, s1);
  const snapBlocksPass = snapPass.body?.result?.content || [];
  const capFiles = fs.existsSync(path.join(home, '.easy-mcp', 'captures')) ? fs.readdirSync(path.join(home, '.easy-mcp', 'captures')) : [];
  ok(
    'computer-use: saves external screenshots with dimensions (single text block by default, raw image when passExternalImages=true)',
    snapBlocksDefault.length === 1 && snapTextDefault.includes('SNAP_OK') && snapTextDefault.includes('1x1') && snapTextDefault.includes('saved:') && capFiles.length >= 1 && snapBlocksPass.length === 2 && snapBlocksPass[1]?.type === 'image',
    JSON.stringify({ defLen: snapBlocksDefault.length, snapTextDefault, capFiles: capFiles.length, passLen: snapBlocksPass.length })
  );

  // Persistent LSP code_intel: diagnostics push + live update on edit_file, definition, references, hover, symbols, workspace_symbols, secret guard & restart
  const fakeLspJs = path.join(home, 'fake-lsp.js');
  fs.writeFileSync(fakeLspJs, `
    let buf = Buffer.alloc(0);
    const docs = new Map();
    function send(obj) {
      const b = Buffer.from(JSON.stringify(obj), 'utf8');
      process.stdout.write('Content-Length: ' + b.length + '\\r\\n\\r\\n');
      process.stdout.write(b);
    }
    function publishDiags(uri, text) {
      const diags = [];
      text.split(/\\r?\\n/).forEach((line, idx) => {
        const col = line.indexOf('BUG_HERE');
        if (col >= 0) {
          diags.push({
            range: { start: { line: idx, character: col }, end: { line: idx, character: col + 8 } },
            severity: 1,
            code: 'FAKE001',
            source: 'fake-lsp',
            message: 'Synthetic bug marker found',
          });
        }
      });
      send({ jsonrpc: '2.0', method: 'textDocument/publishDiagnostics', params: { uri, diagnostics: diags } });
    }
    process.stdin.on('data', chunk => {
      buf = Buffer.concat([buf, chunk]);
      while (true) {
        const sep = buf.indexOf('\\r\\n\\r\\n');
        if (sep < 0) break;
        const hdr = buf.slice(0, sep).toString('ascii');
        const m = /Content-Length:\\s*(\\d+)/i.exec(hdr);
        if (!m) { buf = buf.slice(sep + 4); continue; }
        const len = parseInt(m[1], 10);
        if (buf.length < sep + 4 + len) break;
        const body = buf.slice(sep + 4, sep + 4 + len).toString('utf8');
        buf = buf.slice(sep + 4 + len);
        let msg; try { msg = JSON.parse(body); } catch { continue; }
        if (msg.method === 'initialize') {
          send({ jsonrpc: '2.0', id: msg.id, result: { capabilities: { textDocumentSync: 1, hoverProvider: true, definitionProvider: true, referencesProvider: true, documentSymbolProvider: true, workspaceSymbolProvider: true } } });
        } else if (msg.method === 'textDocument/didOpen') {
          const td = msg.params.textDocument;
          docs.set(td.uri, td.text);
          publishDiags(td.uri, td.text);
        } else if (msg.method === 'textDocument/didChange') {
          const uri = msg.params.textDocument.uri;
          const text = msg.params.contentChanges?.[0]?.text || '';
          docs.set(uri, text);
          publishDiags(uri, text);
        } else if (msg.method === 'textDocument/definition') {
          send({ jsonrpc: '2.0', id: msg.id, result: [{ uri: msg.params.textDocument.uri, range: { start: { line: 0, character: 3 }, end: { line: 0, character: 11 } } }] });
        } else if (msg.method === 'textDocument/references') {
          const uri = msg.params.textDocument.uri;
          send({ jsonrpc: '2.0', id: msg.id, result: [
            { uri, range: { start: { line: 0, character: 3 }, end: { line: 0, character: 11 } } },
            { uri, range: { start: { line: 2, character: 2 }, end: { line: 2, character: 10 } } },
          ] });
        } else if (msg.method === 'textDocument/hover') {
          send({ jsonrpc: '2.0', id: msg.id, result: { contents: { kind: 'markdown', value: 'fn greet_me() -> str (pid ' + process.pid + ')' } } });
        } else if (msg.method === 'textDocument/documentSymbol') {
          send({ jsonrpc: '2.0', id: msg.id, result: [{ name: 'greet_me', kind: 12, detail: '() -> str', selectionRange: { start: { line: 0, character: 3 }, end: { line: 0, character: 11 } } }] });
        } else if (msg.method === 'workspace/symbol') {
          const firstUri = [...docs.keys()][0] || '';
          send({ jsonrpc: '2.0', id: msg.id, result: [{ name: 'greet_me', kind: 12, location: { uri: firstUri, range: { start: { line: 0, character: 3 }, end: { line: 0, character: 11 } } } }] });
        } else if (msg.method === 'shutdown') {
          send({ jsonrpc: '2.0', id: msg.id, result: null });
        } else if (msg.method === 'exit') {
          process.exit(0);
        }
      }
    });
  `);
  await new Promise(r => setTimeout(r, 30));
  const lspCfg = JSON.parse(fs.readFileSync(cfgFile, 'utf8'));
  lspCfg.lspServers = {
    fake_lsp: {
      enabled: true,
      command: process.execPath,
      args: [fakeLspJs],
      extensions: ['.fkl'],
      languageIds: ['fakelang'],
      timeoutMs: 5000,
    },
  };
  fs.writeFileSync(cfgFile, JSON.stringify(lspCfg, null, 2));
  fs.writeFileSync(path.join(proj, 'sample.fkl'), 'fn greet_me() {\n  BUG_HERE\n  greet_me()\n}\n');

  const lspDiag1 = await call('code_intel', { action: 'diagnostics', path: 'sample.fkl' }, s1);
  const lspDef = await call('code_intel', { action: 'definition', path: 'sample.fkl', line: 3, character: 3 }, s1);
  const lspRefs = await call('code_intel', { action: 'references', path: 'sample.fkl', line: 1, character: 4 }, s1);
  const lspHover = await call('code_intel', { action: 'hover', path: 'sample.fkl', line: 1, character: 4 }, s1);
  const lspSyms = await call('code_intel', { action: 'symbols', path: 'sample.fkl' }, s1);
  const lspWsSyms = await call('code_intel', { action: 'workspace_symbols', language: 'fake_lsp', query: 'greet' }, s1);
  const lspStatus1 = JSON.parse(await call('code_intel', { action: 'status' }, s1));
  const pid1 = (lspStatus1.running || []).find(r => r.name === 'fake_lsp')?.pid;
  ok(
    'code_intel: persistent LSP serves diagnostics, definition, references, hover, symbols & workspace_symbols',
    lspDiag1.includes('FAKE001') && lspDiag1.includes('sample.fkl:2:3') && lspDef.includes('sample.fkl:1:4') && lspRefs.includes('sample.fkl:3:3') && lspHover.includes(`pid ${pid1}`) && lspSyms.includes('[function] greet_me (L1)') && lspWsSyms.includes('greet_me'),
    JSON.stringify({ pid1, lspDiag1, lspDef, lspRefs, lspHover, lspSyms, lspWsSyms })
  );

  // Edit file to clear BUG_HERE, verify same persistent PID updates diagnostics, secret .env blocked, and restart spawns new PID
  await call('edit_file', { path: 'sample.fkl', old_text: 'BUG_HERE', new_text: 'CLEAN_OK' }, s1);
  const lspDiag2 = await call('code_intel', { action: 'diagnostics', path: 'sample.fkl' }, s1);
  const lspEnvBlocked = await call('code_intel', { action: 'diagnostics', path: '.env', language: 'fake_lsp' }, s1);
  const lspRestart = await call('code_intel', { action: 'restart', language: 'fake_lsp' }, s1);
  const lspHover2 = await call('code_intel', { action: 'hover', path: 'sample.fkl', line: 1, character: 4 }, s1);
  const lspStatus2 = JSON.parse(await call('code_intel', { action: 'status' }, s1));
  const pid2 = (lspStatus2.running || []).find(r => r.name === 'fake_lsp')?.pid;
  ok(
    'code_intel: live didChange clears diagnostics on same PID, blocks .env, and restart respawns cleanly',
    lspDiag2.includes(`pid ${pid1}`) && lspDiag2.includes('0 diagnostics') && /secret/i.test(lspEnvBlocked) && lspRestart.includes('fake_lsp') && !!pid2 && pid2 !== pid1 && lspHover2.includes(`pid ${pid2}`),
    JSON.stringify({ pid1, pid2, lspDiag2, lspEnvBlocked, lspRestart, lspHover2 })
  );

  await killAndWait(uiProc);
  await fetch(`${B}/api/shutdown`, { method: 'POST', headers: admHdr });
  await killAndWait(srv, 3000, 1000);

  // Per-session Git worktree isolation E2E test (parallel sessions, separate branches, clean vs preserved cleanup)
  const wtRepo = fs.mkdtempSync(path.join(os.tmpdir(), 'easymcp-wt-'));
  const wtPort = await freePort();
  const wtTok = 'w'.repeat(48);
  const gitWt = (...a) => execFileSync('git', a, { cwd: wtRepo, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
  gitWt('init');
  gitWt('config', 'user.name', 'Test');
  gitWt('config', 'user.email', 'test@example.com');
  fs.writeFileSync(path.join(wtRepo, 'code.txt'), 'main-version\n');
  gitWt('add', '.');
  gitWt('commit', '-m', 'init');

  const wtSrv = spawn(BIN, ['serve', wtRepo, '--port', String(wtPort), '--no-tunnel', '--no-open', '--worktree-isolation'], {
    env: { ...process.env, EASY_MCP_TOKEN: wtTok, HOME: home, USERPROFILE: home },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let wtLog = '';
  wtSrv.stdout.on('data', d => (wtLog += d));
  wtSrv.stderr.on('data', d => (wtLog += d));
  for (let i = 0; i < 50 && !wtLog.includes(String(wtPort)); i++) await new Promise(r => setTimeout(r, 100));
  const wtBase = `http://127.0.0.1:${wtPort}`;
  const wtAdm = JSON.parse(fs.readFileSync(path.join(home, '.easy-mcp', `admin-${wtPort}.json`), 'utf8'));
  const wtAdmHdr = { 'X-Easy-Mcp-Admin': wtAdm.admin };
  const wtRpc = async (method, params = {}, sid = null) => {
    const headers = { 'Content-Type': 'application/json', Accept: 'application/json, text/event-stream' };
    if (sid) headers['Mcp-Session-Id'] = sid;
    const r = await fetch(`${wtBase}/mcp/${wtTok}`, {
      method: 'POST',
      headers,
      body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }),
    });
    return { sid: r.headers.get('mcp-session-id'), body: await r.json() };
  };
  const wtCall = async (name, args, sid) => {
    const r = await wtRpc('tools/call', { name, arguments: args }, sid);
    return r.body?.result?.content?.[0]?.text || '';
  };

  const sWtA = (await wtRpc('initialize', { protocolVersion: '2025-11-25', clientInfo: { name: 'AgentA' } })).sid;
  const sWtB = (await wtRpc('initialize', { protocolVersion: '2025-11-25', clientInfo: { name: 'AgentB' } })).sid;
  const sWtClean = (await wtRpc('initialize', { protocolVersion: '2025-11-25', clientInfo: { name: 'AgentClean' } })).sid;

  // All 3 sessions access project; A edits + commits, B edits (dirty), Clean only reads
  await wtCall('edit_file', { path: 'code.txt', old_text: 'main-version', new_text: 'from-A' }, sWtA);
  const commitA = await wtCall('git_commit', { message: 'session A work' }, sWtA);
  await wtCall('edit_file', { path: 'code.txt', old_text: 'main-version', new_text: 'from-B' }, sWtB);
  const readClean = await wtCall('read_file', { path: 'code.txt' }, sWtClean);
  const readA = await wtCall('read_file', { path: 'code.txt' }, sWtA);
  const readB = await wtCall('read_file', { path: 'code.txt' }, sWtB);
  const curProjA = await wtCall('get_current_project', {}, sWtA);
  const mainContent = fs.readFileSync(path.join(wtRepo, 'code.txt'), 'utf8');
  const wtList1 = await fetch(`${wtBase}/api/worktrees`, { headers: wtAdmHdr }).then(r => r.json());
  ok(
    'worktree: parallel sessions edit same file in isolation, commit on separate branch, main repo untouched',
    wtList1.enabled === true &&
      (wtList1.worktrees || []).length === 3 &&
      mainContent.trim() === 'main-version' &&
      readA.includes('from-A') &&
      readB.includes('from-B') &&
      readClean.includes('main-version') &&
      curProjA.includes('Session worktree: rebound/session-') &&
      !commitA.startsWith('Error:'),
    JSON.stringify({ mainContent, readA, readB, readClean, curProjA, commitA, wtCount: (wtList1.worktrees || []).length })
  );

  // Closing sessions: Clean worktree is auto-removed; committed A and dirty B are preserved
  await fetch(`${wtBase}/mcp/${wtTok}`, { method: 'DELETE', headers: { 'Mcp-Session-Id': sWtClean } });
  await fetch(`${wtBase}/mcp/${wtTok}`, { method: 'DELETE', headers: { 'Mcp-Session-Id': sWtA } });
  await fetch(`${wtBase}/mcp/${wtTok}`, { method: 'DELETE', headers: { 'Mcp-Session-Id': sWtB } });
  const wtList2 = await fetch(`${wtBase}/api/worktrees`, { headers: wtAdmHdr }).then(r => r.json());
  const forceClean = await fetch(`${wtBase}/api/worktrees/cleanup`, {
    method: 'POST',
    headers: { ...wtAdmHdr, 'Content-Type': 'application/json' },
    body: JSON.stringify({ force: true, deleteBranch: true }),
  }).then(r => r.json());
  const wtList3 = await fetch(`${wtBase}/api/worktrees`, { headers: wtAdmHdr }).then(r => r.json());
  ok(
    'worktree: DELETE /mcp removes clean worktree, preserves committed/dirty ones, and force cleanup removes all',
    (wtList2.worktrees || []).length === 2 &&
      wtList2.worktrees.some(w => w.commitsAhead >= 1) &&
      wtList2.worktrees.some(w => w.dirty === true) &&
      forceClean.success === true &&
      (wtList3.worktrees || []).length === 0,
    JSON.stringify({ wtList2, forceClean, wtList3 })
  );

  await fetch(`${wtBase}/api/shutdown`, { method: 'POST', headers: wtAdmHdr });
  await killAndWait(wtSrv, 3000, 1000);
  rmTemp(wtRepo);

  // Lightweight WSL2 + bubblewrap sandbox E2E test (stub wsl binary via EASY_MCP_WSL, no Docker Desktop)
  const wslTmp = fs.mkdtempSync(path.join(os.tmpdir(), 'easymcp-wsl-'));
  const wslProj = path.join(wslTmp, 'proj');
  const wslTools = path.join(wslTmp, 'outils');
  fs.mkdirSync(wslProj, { recursive: true });
  fs.mkdirSync(wslTools, { recursive: true });
  const rustcCand = [
    path.join(os.homedir(), '.cargo', 'bin', process.platform === 'win32' ? 'rustc.exe' : 'rustc'),
    'rustc',
  ].find(p => p === 'rustc' || fs.existsSync(p));
  const outBin = path.join(os.tmpdir(), 'rebound-test-fake-wsl-v1' + (process.platform === 'win32' ? '.exe' : ''));
  let fakeWslBin = fs.existsSync(outBin) ? outBin : null;
  if (!fakeWslBin && rustcCand) {
    const srcRs = path.join(wslTmp, 'fake_wsl.rs');
    fs.writeFileSync(
      srcRs,
      `fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if args == vec!["-l", "-v"] {
          println!("  NAME              STATE           VERSION");
          println!("* fake-bwrap        Stopped         2");
          return;
        }
        if let Some(cmd) = args.get(5) {
          if cmd.contains("cat /etc/wsl.conf") {
            println!("[interop]\\nenabled=false");
            return;
          }
          if cmd.contains("WSLInterop") {
            println!("INTEROP_OFF\\nBWRAP_OK");
            return;
          }
        }
        let leaked = std::env::vars().any(|(k, _)| k.to_ascii_uppercase().starts_with("EASY_MCP_"));
        println!("FAKE_WSL_DISTRO={}", args.get(1).map(|s| s.as_str()).unwrap_or(""));
        println!("FAKE_WSL_WORK={}", args.get(7).map(|s| s.as_str()).unwrap_or(""));
        println!("FAKE_WSL_CWD={}", args.get(8).map(|s| s.as_str()).unwrap_or(""));
        println!("FAKE_WSL_TOOLS={}", args.get(9).map(|s| s.as_str()).unwrap_or(""));
        println!("FAKE_WSL_UNSHARE_NET={}", args.get(10).map(|s| s.as_str()).unwrap_or(""));
        println!("FAKE_WSL_CMD={}", args.get(11).map(|s| s.as_str()).unwrap_or(""));
        println!("FAKE_WSL_BWRAP={}", args.get(5).map(|s| s.contains("exec bwrap") && s.contains("--unshare-net")).unwrap_or(false));
        println!("FAKE_WSL_LEAKED_ENV={}", leaked);
      }\n`
    );
    try {
      const tmpOut = path.join(wslTmp, 'fake-wsl-build' + (process.platform === 'win32' ? '.exe' : ''));
      execFileSync(rustcCand, [srcRs, '-o', tmpOut], { stdio: ['ignore', 'pipe', 'pipe'] });
      try { fs.copyFileSync(tmpOut, outBin); fakeWslBin = outBin; } catch { fakeWslBin = tmpOut; }
    } catch {}
  }

  const wslPort = await freePort();
  const wslTok = 'b'.repeat(48);
  const wslEnv = {
    ...process.env,
    EASY_MCP_TOKEN: wslTok,
    EASY_MCP_SANDBOX_TOOLS_DIR: wslTools,
    HOME: home,
    USERPROFILE: home,
  };
  if (fakeWslBin) wslEnv.EASY_MCP_WSL = fakeWslBin;

  if (fakeWslBin) {
    const chkOut = execFileSync(BIN, ['sandbox', 'check-wsl', '--distro', 'fake-bwrap'], {
      env: wslEnv,
      encoding: 'utf8',
    });
    const chkJson = JSON.parse(chkOut);
    ok(
      'sandbox check-wsl verifies WSL 2 distro, [interop] enabled=false, and bwrap availability',
      chkJson.ready === true && chkJson.wslVersion === 2 && chkJson.interopDisabledInConf === true && chkJson.interopRuntimeBlocked === true && chkJson.bwrapInstalled === true,
      chkOut
    );
  }

  const wslSrv = spawn(
    BIN,
    ['serve', wslProj, '--port', String(wslPort), '--no-tunnel', '--no-open', '--sandbox-wsl', 'fake-bwrap', '--sandbox-wsl-net', 'none'],
    { env: wslEnv, stdio: ['ignore', 'pipe', 'pipe'] }
  );
  let wslLog = '';
  wslSrv.stdout.on('data', d => (wslLog += d));
  wslSrv.stderr.on('data', d => (wslLog += d));
  for (let i = 0; i < 50 && !wslLog.includes(String(wslPort)); i++) await new Promise(r => setTimeout(r, 100));
  const wslBase = `http://127.0.0.1:${wslPort}`;
  const wslAdm = JSON.parse(fs.readFileSync(path.join(home, '.easy-mcp', `admin-${wslPort}.json`), 'utf8'));
  const wslAdmHdr = { 'X-Easy-Mcp-Admin': wslAdm.admin };
  const wslStatus = await fetch(`${wslBase}/api/dashboard`, { headers: wslAdmHdr }).then(r => r.json());
  const wslRpc = async (method, params = {}, sid = null) => {
    const headers = { 'Content-Type': 'application/json', Accept: 'application/json, text/event-stream' };
    if (sid) headers['Mcp-Session-Id'] = sid;
    const r = await fetch(`${wslBase}/mcp/${wslTok}`, {
      method: 'POST',
      headers,
      body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }),
    });
    return { sid: r.headers.get('mcp-session-id'), body: await r.json() };
  };
  const sWsl = (await wslRpc('initialize', { protocolVersion: '2025-11-25', clientInfo: { name: 'WslTest' } })).sid;
  const wslToolsList = JSON.stringify((await wslRpc('tools/list', {}, sWsl)).body);
  const wslOverview = (await wslRpc('resources/read', { uri: 'rebound://project/overview' }, sWsl)).body?.result?.contents?.[0]?.text || '';
  let wslExecOut = '';
  if (fakeWslBin) {
    wslExecOut = (await wslRpc('tools/call', { name: 'execute_command', arguments: { command: 'echo hello-bwrap' } }, sWsl)).body?.result?.content?.[0]?.text || '';
  }
  ok(
    'wsl-bwrap sandbox: --sandbox-wsl enables shell, hides fetch_url, exposes sandboxEngine=wsl-bwrap, and routes execute_command via bwrap without EASY_MCP_* env',
    wslStatus.sandbox === true &&
      wslStatus.sandboxEngine === 'wsl-bwrap' &&
      wslStatus.disableShell === false &&
      !wslToolsList.includes('"fetch_url"') &&
      wslOverview.includes('Sandbox: wsl-bwrap:fake-bwrap (net=none)') &&
      (!fakeWslBin ||
        (wslExecOut.includes('FAKE_WSL_DISTRO=fake-bwrap') &&
          wslExecOut.includes('FAKE_WSL_CWD=/travail') &&
          wslExecOut.includes('FAKE_WSL_UNSHARE_NET=1') &&
          wslExecOut.includes('FAKE_WSL_CMD=echo hello-bwrap') &&
          wslExecOut.includes('FAKE_WSL_BWRAP=true') &&
          wslExecOut.includes('FAKE_WSL_LEAKED_ENV=false'))),
    JSON.stringify({ wslStatus: { sandbox: wslStatus.sandbox, sandboxEngine: wslStatus.sandboxEngine, disableShell: wslStatus.disableShell }, wslOverview, wslExecOut })
  );
  await fetch(`${wslBase}/api/shutdown`, { method: 'POST', headers: wslAdmHdr });
  await killAndWait(wslSrv, 3000, 1000);

  // Native Linux bubblewrap sandbox engine (--sandbox-bwrap) E2E check
  const bwrapPort = await freePort();
  const bwrapTok = 'c'.repeat(48);
  const bwrapEnv = {
    ...process.env,
    EASY_MCP_TOKEN: bwrapTok,
    EASY_MCP_SANDBOX_TOOLS_DIR: wslTools,
    HOME: home,
    USERPROFILE: home,
  };
  const bwrapSrv = spawn(
    BIN,
    ['serve', wslProj, '--port', String(bwrapPort), '--no-tunnel', '--no-open', '--sandbox-bwrap', '--sandbox-net', 'none'],
    { env: bwrapEnv, stdio: ['ignore', 'pipe', 'pipe'] }
  );
  let bwrapLog = '';
  bwrapSrv.stdout.on('data', d => (bwrapLog += d));
  bwrapSrv.stderr.on('data', d => (bwrapLog += d));
  for (let i = 0; i < 50 && !bwrapLog.includes(String(bwrapPort)); i++) await new Promise(r => setTimeout(r, 100));
  const bwrapBase = `http://127.0.0.1:${bwrapPort}`;
  const bwrapAdm = JSON.parse(fs.readFileSync(path.join(home, '.easy-mcp', `admin-${bwrapPort}.json`), 'utf8'));
  const bwrapAdmHdr = { 'X-Easy-Mcp-Admin': bwrapAdm.admin };
  const bwrapStatus = await fetch(`${bwrapBase}/api/dashboard`, { headers: bwrapAdmHdr }).then(r => r.json());
  const bwrapRpc = async (method, params = {}, sid = null) => {
    const headers = { 'Content-Type': 'application/json', Accept: 'application/json, text/event-stream' };
    if (sid) headers['Mcp-Session-Id'] = sid;
    const r = await fetch(`${bwrapBase}/mcp/${bwrapTok}`, {
      method: 'POST',
      headers,
      body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }),
    });
    return { sid: r.headers.get('mcp-session-id'), body: await r.json() };
  };
  const sBwrap = (await bwrapRpc('initialize', { protocolVersion: '2025-11-25', clientInfo: { name: 'BwrapTest' } })).sid;
  const bwrapToolsList = JSON.stringify((await bwrapRpc('tools/list', {}, sBwrap)).body);
  const bwrapOverview = (await bwrapRpc('resources/read', { uri: 'rebound://project/overview' }, sBwrap)).body?.result?.contents?.[0]?.text || '';
  ok(
    'native Linux bwrap sandbox: --sandbox-bwrap enables shell, hides fetch_url, and reports sandboxEngine=bwrap',
    bwrapStatus.sandbox === true &&
      bwrapStatus.sandboxEngine === 'bwrap' &&
      bwrapStatus.disableShell === false &&
      !bwrapToolsList.includes('"fetch_url"') &&
      bwrapOverview.includes('Sandbox: bwrap:linux (net=none)'),
    JSON.stringify({ bwrapStatus: { sandbox: bwrapStatus.sandbox, sandboxEngine: bwrapStatus.sandboxEngine, disableShell: bwrapStatus.disableShell }, bwrapOverview })
  );
  await fetch(`${bwrapBase}/api/shutdown`, { method: 'POST', headers: bwrapAdmHdr });
  await killAndWait(bwrapSrv, 3000, 1000);
  rmTemp(wslTmp);

  console.log(res.join('\n'));
  rmTemp(proj);
  rmTemp(home);
  process.exit(res.some(r => r.startsWith('FAIL')) ? 1 : 0);
})().catch(e => {
  console.log(res.join('\n'));
  console.error('ERROR:', e, '\nLOG:', log);
  srv.kill();
  process.exit(2);
});
