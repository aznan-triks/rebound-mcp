// Starting Rebound as its user sees it: five saved projects, a saved theme, language and tab, and a real browser that
// notes what the page looks like at every frame. The first image must already be the right one, each connection is
// shown as it is made, nothing jumps afterwards, and at rest the page draws nothing.
// Usage: node test-startup.js [path to the rebound-mcp binary]
'use strict';
const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { BROWSER, REBOUND, sleep, waitFor, killTree, freePort, openBrowser } = require('./test-browser-view.js');

const THEME = 'daylight', PROJECTS = ['atlas', 'boutique', 'carnet', 'delta', 'echo'];
const TEXTS = JSON.parse(fs.readFileSync(path.join(__dirname, 'interface', 'textes.json'), 'utf8'));
const REST_FRAMES_MAX = 20, REST_MS = 4000;

// Runs in the page from its very first instant.
const WATCH = `(() => {
  const seen = window.__seen = [];
  const note = () => {
    const d = document.documentElement, b = document.body, s = document.getElementById('demarrage');
    if (b) {
      const tab = document.querySelector('[data-onglet][aria-selected="true"]');
      const now = {
        t: Math.round(performance.now()), theme: b.dataset.theme, mode: d.dataset.mode, lang: d.lang, bg: getComputedStyle(b).backgroundColor,
        start: s ? s.dataset.mode + (s.classList.contains('fini') ? ' end' : '') : '', title: s ? s.querySelector('.dem-titre').textContent : '',
        steps: s ? [...s.querySelectorAll('[data-step]')].map(e => e.dataset.step + '=' + e.dataset.state + ':' + e.querySelector('.dem-detail').textContent) : [],
        tab: tab ? tab.dataset.onglet : ''
      };
      const key = JSON.stringify({ ...now, t: 0 });
      if (key !== note.last) { note.last = key; seen.push(now); }
    }
    requestAnimationFrame(note);
  };
  requestAnimationFrame(note);
})()`;

async function main() {
  if (!BROWSER) { console.log('OK   test-startup skipped (no Chromium browser here)'); return; }
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'rebound-start-')), home = path.join(root, 'home'), data = path.join(home, '.easy-mcp');
  fs.mkdirSync(data, { recursive: true });
  const list = [];
  for (const [i, name] of PROJECTS.entries()) {
    const folder = path.join(root, name);
    fs.mkdirSync(folder);
    list.push({ id: 'p' + i, slug: name, folder, port: await freePort(), token: String(i).repeat(48), autostart: true });
  }
  fs.writeFileSync(path.join(data, 'permanent-instances.json'), JSON.stringify(list));
  fs.writeFileSync(path.join(data, 'interface.json'), JSON.stringify({ theme: THEME, langue: 'fr', activeTab: 'reglages', onboardingDone: true }));
  const env = {
    ...process.env, HOME: home, USERPROFILE: home, LOCALAPPDATA: home, XDG_DATA_HOME: home, XDG_CONFIG_HOME: home, REBOUND_MCP_HOME: data,
    EASY_MCP_TUNNEL: 'none', EASY_MCP_NO_TS_BOUNCE: '1', EASY_MCP_NO_UPDATE_CHECK: '1', EASY_MCP_NO_OS_NOTIFY: '1', EASY_MCP_NO_EXT_DEV_SYNC: '1'
  };
  const fails = [];
  const ok = (name, good, info = '') => { console.log((good ? 'OK   ' : 'FAIL ') + name + (good ? '' : `\n     ${info}`)); if (!good) fails.push(name); };
  let ui, browser;
  try {
    browser = await openBrowser(path.join(root, 'profile'), '1320,840');
    const page = await browser.open('about:blank');
    await browser.send('Target.activateTarget', { targetId: page.targetId });
    await page.send('Emulation.setFocusEmulationEnabled', { enabled: true });
    await page.send('Page.enable');
    await page.send('Page.addScriptToEvaluateOnNewDocument', { source: WATCH });
    let frames = 0;
    browser.listen(d => {
      if (d.method !== 'Page.screencastFrame') return;
      frames++;
      page.send('Page.screencastFrameAck', { sessionId: d.params.sessionId }).catch(() => {});
    });
    let out = '';
    ui = spawn(REBOUND, ['ui', '--no-browser'], { cwd: root, env, windowsHide: true });
    ui.stdout.on('data', d => { out += d; });
    const m = await waitFor(() => out.match(/127\.0\.0\.1:(\d+)\/\?t=([0-9a-f]+)/), 'the server address', 20000);
    await page.send('Page.navigate', { url: `http://127.0.0.1:${m[1]}/?t=${m[2]}` });
    const seen = () => page.evaluate('JSON.stringify(window.__seen || [])').then(JSON.parse);
    await waitFor(async () => { const s = await seen(); return s.length && !s.at(-1).start && s.at(-1).tab; }, 'the end of the start screen', 30000);
    await sleep(600);
    const all = await seen(), first = all[0], text = JSON.stringify(all.map(s => [s.t, s.start, s.theme, s.lang, s.tab, s.steps.join(' ')]));
    const only = key => [...new Set(all.map(s => s[key]))];

    ok('the first image is the start screen, in the saved theme and language', first.start === 'plein' && first.theme === THEME && first.mode === 'clair' && first.lang === 'fr' && first.title === TEXTS.fr['ui.boot.title'], JSON.stringify(first));
    ok('theme, colours and language never change during the start', only('theme').length === 1 && only('bg').length === 1 && only('lang').length === 1, text);
    const open = all.filter(s => s.start !== 'plein').map(s => s.tab);
    ok('the page appears on the saved tab and stays there', open.length > 0 && open.every(t => t === 'reglages'), JSON.stringify(open));
    ok('every project is counted until all are there', all.some(s => s.steps.some(x => x.startsWith(`projects=ok:${PROJECTS.length} sur ${PROJECTS.length}`))), text);
    ok('no text of the start screen is left unfilled', !text.includes('{{') && !JSON.stringify(all.map(s => s.title)).includes('{{'), text);
    ok('the browser connection is told too', all.some(s => s.steps.some(x => /^browser=(ok|idle|run):./.test(x))), text);

    await page.send('Page.navigate', { url: `http://127.0.0.1:${m[1]}/?t=${m[2]}&again=1` });
    await waitFor(async () => { const s = await seen(); return s.length && !s.at(-1).start && s.at(-1).tab; }, 'the page after a reload', 15000);
    const again = await seen();
    ok('a reload does not replay the connections', again.every(s => s.start !== 'carte' || s.steps.some(x => x.startsWith('browser=run'))), JSON.stringify(again.map(s => s.start)));

    // The state pill blinks for as long as a tunnel is pending: it must not make the whole window draw itself again.
    await page.evaluate(`document.getElementById('demarrage')?.remove(); ouvrirOnglet('lancer', false); 1`);
    await sleep(2500);
    const blur = await page.evaluate(`['.barre', '.carte'].filter(s => getComputedStyle(document.querySelector(s)).backdropFilter !== 'none').join()`);
    ok('no blur behind the bar and the cards', blur === '', blur);
    const metric = async () => Object.fromEntries((await page.send('Performance.getMetrics')).metrics.map(x => [x.name, x.value]));
    await page.send('Performance.enable');
    frames = 0;
    await page.send('Page.startScreencast', { format: 'jpeg', quality: 20, maxWidth: 330, maxHeight: 210 });
    const before = await metric();
    await sleep(REST_MS);
    const after = await metric(), busy = (after.TaskDuration - before.TaskDuration) / (REST_MS / 1000) * 100;
    await page.send('Page.stopScreencast');
    console.log(`     at rest: ${frames} images in ${REST_MS / 1000} s, page busy ${busy.toFixed(2)} % of the time`);
    ok('at rest the window hardly draws anything', frames <= REST_FRAMES_MAX, `${frames} images`);
  } finally {
    if (ui) killTree(ui);
    if (browser) killTree(browser.child);
    await sleep(300);
    try { fs.rmSync(root, { recursive: true, force: true }); } catch {}
  }
  if (fails.length) throw new Error(`${fails.length} check(s) failed`);
  console.log('OK   test-startup');
}

main().then(() => process.exit(0), err => { console.error(`FAIL ${err.message}`); process.exit(1); });
