// Start screen: a ball bounces from one connection to the next as each one is really made.
// Covers the page until it is ready, then follows the rest from a small card. Runs before app.js.
(() => {
  const el = document.getElementById('demarrage');
  if (!el) return;
  const q = new URLSearchParams(location.search);
  const token = q.get('t') || (() => { try { return sessionStorage.getItem('jeton'); } catch { return ''; } })() || '';
  const COVER_MAX_MS = 2500, READY_HOLD_MS = 1600, BROWSER_WAIT_MS = 9000, POLL_MS = 350, GIVE_UP_MS = 120000;
  const t0 = performance.now(), age = () => performance.now() - t0;
  const ORDER = ['server', 'tunnel', 'projects', 'browser'];
  const step = name => el.querySelector(`[data-step="${name}"]`);
  const ball = el.querySelector('.dem-balle');
  let pageReady = false, last = null, at = -1, over = false, lost = 0;

  const say = (name, state, text) => {
    const s = step(name), d = s.querySelector('.dem-detail');
    if (s.dataset.state !== state) s.dataset.state = state;
    if (d.textContent !== text) d.textContent = text;
  };
  const words = key => el.dataset[key] || '';
  const fill = (key, vars) => words(key).replace(/\{(\w+)\}/g, (_, k) => vars[k] ?? '');

  // The ball leaves for the first step still running; it stays on the last one once all are settled.
  function bounceTo(i) {
    if (i === at) return;
    const from = at < 0 ? 0 : at;
    at = i;
    const x = k => `${(k + .5) * 100 / ORDER.length}cqw`;
    ball.style.transform = `translate(${x(i)}, 0)`;
    if (document.body.classList.contains('animations-reduites') || matchMedia('(prefers-reduced-motion: reduce)').matches) return;
    const mid = `${((from + i) / 2 + .5) * 100 / ORDER.length}cqw`;
    ball.animate([
      { transform: `translate(${x(from)}, 0) scale(1.15, .8)`, easing: 'cubic-bezier(.2,.7,.4,1)' },
      { transform: `translate(${mid}, -34px) scale(.95, 1.08)`, easing: 'cubic-bezier(.6,0,.8,.3)' },
      { transform: `translate(${x(i)}, 0) scale(1.2, .75)`, offset: .82, easing: 'ease-out' },
      { transform: `translate(${x(i)}, 0) scale(1)` }
    ], { duration: 460 });
  }

  function draw() {
    const s = last;
    say('server', 'ok', words('ok'));
    if (s) {
      const p = s.projects, settled = p.ready + p.failed;
      const tunnel = { waiting: ['run', 'connecting'], ready: ['ok', 'ok'], failed: ['warn', 'tunnelFailed'], offline: ['warn', 'offline'], off: ['idle', 'unused'] }[s.tunnel] || ['run', 'connecting'];
      say('tunnel', tunnel[0], words(tunnel[1]));
      if (!p.total) say('projects', s.done ? 'idle' : 'run', words(s.done ? 'noProjects' : 'connecting'));
      else if (settled < p.total && !s.done) say('projects', 'run', fill('progress', { n: settled, total: p.total }) + (p.current ? ` · ${p.current}` : ''));
      else if (p.failed) say('projects', 'warn', fill('failed', { n: p.failed, total: p.total }));
      else say('projects', 'ok', fill('progress', { n: p.ready, total: p.total }));
      if (s.browsers.length) say('browser', 'ok', s.browsers.join(', '));
      else if (s.ageMs > BROWSER_WAIT_MS) say('browser', 'idle', words('noBrowser'));   // age of Rebound, not of the page: a reload does not look again
      else say('browser', 'run', words('searching'));
    }
    const running = ORDER.findIndex(n => step(n).dataset.state === 'run');
    bounceTo(running < 0 ? ORDER.length - 1 : running);
    const all = s && s.done && running < 0;
    if (pageReady && el.dataset.mode === 'plein' && (all || (s && s.done) || age() > COVER_MAX_MS)) uncover(all);
    if (all && el.dataset.mode === 'carte') finish();
  }
  function uncover(all) {
    // Already connected (page reloaded): nothing to follow, the page simply appears.
    if (all) { over = true; el.classList.add('fini'); setTimeout(() => el.remove(), 320); return; }
    el.classList.add('change');
    setTimeout(() => { el.dataset.mode = 'carte'; el.classList.remove('change'); draw(); }, 220);
  }
  function finish() {
    if (over) return;
    over = true;
    el.querySelector('.dem-titre').textContent = words('ready');
    setTimeout(() => { el.classList.add('fini'); setTimeout(() => el.remove(), 320); }, READY_HOLD_MS);
  }
  async function follow() {
    while (!over && age() < GIVE_UP_MS) {
      try {
        const r = await fetch('./api/startup', { headers: { 'X-Token': token } });
        if (!r.ok) break;
        last = await r.json(); lost = 0;
      } catch { if (++lost > 8) break; }
      if (!over) draw();
      await new Promise(ok => setTimeout(ok, POLL_MS));
    }
    if (!over) { over = true; el.remove(); }
  }
  el.querySelector('.dem-fermer').addEventListener('click', () => { over = true; el.remove(); });
  document.addEventListener('rebound-ready', () => { pageReady = true; draw(); }, { once: true });
  draw();
  follow();
})();
