// Test of "Gemini Live" Studio: logic (diff, highlighting, windowing) and server scene feed (read, write, cmd, tree, secrets).
const { spawn } = require('child_process');
const fs = require('fs'), os = require('os'), path = require('path');
const { diffLignes, fenetre, surligner, choisirEntree, reperes, choisirFilm, opType, opText, diffIntraLigne, marquerPlagesHtml, enrichirOpsDiffIntra, peutAnimer, dureeCurseur, SEUILS_RATTRAPAGE } = require('./interface/scene-logique.js');
const http = require('http'), net = require('net');
const freePort = () => new Promise((res, rej) => { const s = net.createServer(); s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => res(p)); }); s.on('error', rej); });
const res = []; const ok = (n, c, info = '') => res.push((c ? 'OK   ' : 'FAIL ') + ' ' + n + (c ? '' : '  -> ' + String(info).slice(0, 400)));

// ---- logic ----
const refait = (ops, sauf) => ops.filter(o => o.type !== sauf).map(o => o.t).join('\n');
const cas = [['', 'a\nb'], ['a\nb', ''], ['a\nb\nc', 'a\nX\nc'], ['a\nb\nc', 'a\nb\nc'], ['a\nc', 'a\nb\nc'], ['a\nb\nc', 'a\nc'], ['x', 'y']];
let bons = 0;
for (let k = 0; k < 300; k++) { // random: 300 pairs of small files
  const g = () => Array.from({ length: Math.floor(Math.random() * 12) }, () => 'abcd'[Math.floor(Math.random() * 4)]).join('\n');
  cas.push([g(), g()]);
}
for (const [a, b] of cas) { const ops = diffLignes(a, b); if (refait(ops, '-') === b && refait(ops, '+') === a) bons++; }
ok(`diff: before and after reconstruct (${bons}/${cas.length})`, bons === cas.length);
{ const ops = diffLignes('a\nb\nc', 'a\nX\nc'); ok('diff: removal before addition, line numbers', ops.map(o => o.type + o.n).join(',') === ' 1,-0,+2, 3', JSON.stringify(ops)); }
{ const avant = Array.from({ length: 1000 }, (_, i) => 'l' + i).join('\n'), apres = avant.replace('l500', 'CHANGE');
  const f = fenetre(diffLignes(avant, apres), 3);
  ok('window: only lines around change', f.length === 10 && f[0].type === '\u2026' && f[0].saute === 497 && f.at(-1).saute === 496, JSON.stringify(f.map(o => o.type + (o.saute || ''))));
  const gros = Array.from({ length: 1000 }, (_, i) => 'z' + i).join('\n');
  ok('diff: large file completely changed (fallback without LCS)', refait(diffLignes(avant, gros), '-') === gros); }
ok('highlighting: HTML escaped', !surligner('<img src=x onerror=alert(1)>', 'js').includes('<img'), surligner('<img src=x>', 'js'));
ok('highlighting: keyword, string, number, comment', /class="k">const<.*class="s">&quot;a&quot;<.*class="n">42<.*class="c">\/\/ end</.test(surligner('const x = "a" + 42 // end', 'js')), surligner('const x = "a" + 42 // end', 'js'));
ok('highlighting: Lua -- comment', /class="c">-- note</.test(surligner('local v = 1 -- note', 'lua')));
ok('preview: shallowest index.html chosen', choisirEntree(['docs/a.html', 'web/index.html', 'b.html', 'node_modules/x/index.html']) === 'b.html' && choisirEntree(['a/z.html', 'a/index.html']) === 'a/index.html' && choisirEntree(['x.js']) === '');
{ const r = reperes([' ', '-', '+', ' ']); ok('markers: one mark per changed line, at its position', r.length === 2 && r[0].t === '-' && r[0].pos === 0.25 && r[1].pos === 0.5, JSON.stringify(r)); }
{
  // opType / opText normalization across JS and Rust pre=1 formats + intra-line diff highlighting
  const jsOp = { type: '+', t: 'const speed = 24;', n: 2 };
  const rustRem = { t: '-', n: 0, x: 'const speed = 16;', h: '<span class="k">const</span> speed = <span class="n">16</span>;' };
  const rustAdd = { t: '+', n: 2, x: 'const speed = 24;', h: '<span class="k">const</span> speed = <span class="n">24</span>;' };
  ok('opType/opText: normalize JS and Rust pre=1 ops', opType(jsOp) === '+' && opText(jsOp) === 'const speed = 24;' && opType(rustRem) === '-' && opText(rustRem) === 'const speed = 16;');
  const intra = diffIntraLigne('const speed = 16;', 'const speed = 24;');
  ok('diffIntraLigne: isolates changed token span', intra.del.length === 1 && intra.add.length === 1 && 'const speed = 16;'.slice(intra.del[0][0], intra.del[0][1]) === '16' && 'const speed = 24;'.slice(intra.add[0][0], intra.add[0][1]) === '24', JSON.stringify(intra));
  const opsPair = [rustRem, rustAdd];
  enrichirOpsDiffIntra(opsPair);
  const markedAdd = marquerPlagesHtml(rustAdd.h, rustAdd._addRanges, 'diff-seg-add');
  const markedDel = marquerPlagesHtml(rustRem.h, rustRem._delRanges, 'diff-seg-del');
  ok('marquerPlagesHtml: wraps changed range inside highlighted HTML without breaking tags', markedAdd.includes('<span class="diff-seg-add">24</span>') && markedDel.includes('<span class="diff-seg-del">16</span>'), markedAdd + ' | ' + markedDel);
}

{ const tout = () => true, sansFfmpeg = choisirFilm(tout, false, 1920, 1080), avecFfmpeg = choisirFilm(tout, true, 1920, 1080);
  ok('recording: without ffmpeg prefers hardware H.264 at a compact bitrate', sansFfmpeg.type.includes('avc3') && sansFfmpeg.ext === 'mp4' && sansFfmpeg.debit <= 3.5e6, JSON.stringify(sansFfmpeg));
  ok('recording: with ffmpeg uses resizable H.264 capped at 6 Mbps', avecFfmpeg.type.includes('avc3') && avecFfmpeg.debit <= 6e6 && avecFfmpeg.debit >= 2.5e6, JSON.stringify(avecFfmpeg));
  const fallback = choisirFilm(m => !m.includes('mp4') && !m.includes('h264'), false, 1280, 720);
  ok('recording: no MP4/H264 falls back to VP8 in webm', fallback.ext === 'webm' && fallback.type.includes('vp8'), JSON.stringify(fallback)); }

// ---- Studio animation policy (one policy shared by Solo and Multi) ----
{
  ok('animation policy: animates only if motion allowed, speed is not instant and the queue is not catching up',
    peutAnimer(true, 1, false) === true && peutAnimer(true, 2, false) === true && peutAnimer(false, 1, false) === false && peutAnimer(true, 0, false) === false && peutAnimer(true, 1, true) === false);
  ok('animation policy: catch-up thresholds are named once (Solo 24, Multi 6) and frozen',
    SEUILS_RATTRAPAGE.solo === 24 && SEUILS_RATTRAPAGE.multi === 6 && Object.isFrozen(SEUILS_RATTRAPAGE), JSON.stringify(SEUILS_RATTRAPAGE));
  ok('cursor duration: explicit override wins, short hop while catching up is near-instant',
    dureeCurseur(10, { override: 333 }) === 333 && dureeCurseur(10, { vite: true }) === 90 && dureeCurseur(10, { profil: 'multi', vite: true }) === 85 && dureeCurseur(100, { vite: true }) !== 90);
  ok('cursor duration: clamped per profile, fast speed is x0.65',
    dureeCurseur(0) === 115 && dureeCurseur(1e4) === 280 && dureeCurseur(0, { profil: 'multi' }) === 105 && dureeCurseur(1e4, { profil: 'multi' }) === 250 && dureeCurseur(1e4, { vitesse: 2 }) === Math.round(280 * 0.65));
  // Refactor guard: identical to the former hard-coded Solo/Multi formulas for every distance and speed.
  let identique = true;
  for (let d = 0; d < 800; d += 3) for (const v of [1, 2]) {
    const f = v === 2 ? 0.65 : 1;
    if (dureeCurseur(d, { vitesse: v }) !== Math.round(Math.max(115, Math.min(280, 100 + d * 0.34)) * f)) identique = false;
    if (dureeCurseur(d, { profil: 'multi', vitesse: v }) !== Math.round(Math.max(105, Math.min(250, 95 + d * 0.34)) * f)) identique = false;
  }
  ok('cursor duration: unchanged versus the former Solo/Multi formulas', identique);
}

// ---- Studio timeline and event model ----
{
  const M = require('./interface/scene-logique.js');
  const lecture = { type: 'lu', chemin: 'a.js', outil: 'read_file', lignesHtml: ['x', 'y'], totalLignes: 9, sessionId: 's', debut: 1, fin: 2 };
  const entree = M.entreeLecture(lecture);
  ok('event model: a file read gives one read-only entry with its window',
    !!entree && entree.etat === 'r' && entree.winDebut === 1 && entree.winFin === 2 && entree.hasMore === true && entree.sessionId === 's', JSON.stringify(entree));
  ok('event model: directory and failed reads carry no file content',
    M.peutPorterContenu(lecture) === true && M.peutPorterContenu({ chemin: 'src', outil: 'read_file', isDir: true }) === false && M.peutPorterContenu({ chemin: 'a', outil: 'read_file', ok: false }) === false && M.entreeLecture({ chemin: 'a', outil: 'search_files' }) === null);

  const gros = n => ({ type: 'ecrit', chemin: 'f' + n, entree: { apres: 'x'.repeat(40) } });
  const frise = [gros(1), gros(2), gros(3)];
  M.allegerFrise(frise, 100);
  ok('timeline: only the oldest steps beyond the budget lose their content, and are marked lost',
    frise[0].entree === null && frise[0].perdu === true && !!frise[1].entree && !!frise[2].entree, JSON.stringify(frise));
  const seul = [gros(1)];
  M.allegerFrise(seul, 1);
  ok('timeline: the newest step always keeps its content', !!seul[0].entree);

  // A step captured without content would be refetched from disk: wrong once the path was written again.
  const ecrit = (chemin, apres) => ({ type: 'ecrit', chemin, entree: { chemin, apres } });
  const lue = chemin => ({ type: 'lu', chemin, entree: { chemin, apres: null } });
  const sansContenu = [lue('a'), lue('b'), Object.assign(lue('c'), { port: 1 }), ecrit('a', 'v2'), Object.assign(ecrit('c', 'v2'), { port: 2 })];
  M.allegerFrise(sansContenu, 1000);
  ok('timeline: an uncaptured step is lost only when the same project wrote that path later',
    sansContenu[0].perdu === true && !!sansContenu[1].entree && !!sansContenu[2].entree, JSON.stringify(sansContenu));

  const pas = [{ type: 'lu' }, { type: 'ecrit' }, { type: 'cmd', ok: false }, { type: 'lu' }, { type: 'cmd', ok: true }];
  ok('timeline filter: next and previous jump between matching steps',
    M.pasSuivant(pas, 0, 1, 'ecrit') === 1 && M.pasSuivant(pas, 1, 1, 'ecrit') === -1 && M.pasSuivant(pas, 4, -1, 'erreur') === 2 && M.pasSuivant(pas, 0, 1, '') === 1 && M.pasSuivant(pas, -1, 1, 'erreur') === 2);

  const chg = [{ id: 3 }, { id: 5 }, { id: 6, annule: true }, { id: 8 }];
  ok('rewind: active changes from a step on, newest first',
    JSON.stringify(M.annulablesDepuis(chg, 5)) === '[8,5]' && JSON.stringify(M.annulablesDepuis(chg, 9)) === '[]');
  ok('rewind: refused while the change list lags behind the newest change seen live',
    JSON.stringify(M.annulablesDepuis(chg, 5, 9)) === '[]' && JSON.stringify(M.annulablesDepuis(chg, 5, 8)) === '[8,5]');
  ok('rewind: refused when the change list no longer reaches the step (partial undo would mislead)',
    JSON.stringify(M.annulablesDepuis(chg, 2)) === '[]' && JSON.stringify(M.annulablesDepuis(chg, 0)) === '[]');
}

// ---- frontend JS syntax check (server & preview tests migrated to rust/tests/scene_server.rs) ----
{
  const { spawnSync } = require('child_process');
  const chkApp = spawnSync(process.execPath, ['--check', path.join(__dirname, 'interface', 'app.js')], { encoding: 'utf8' });
  const chkScene = spawnSync(process.execPath, ['--check', path.join(__dirname, 'interface', 'scene-logique.js')], { encoding: 'utf8' });
  const chkModInt = spawnSync(process.execPath, ['--check', path.join(__dirname, 'interface', 'modules', 'integrate.js')], { encoding: 'utf8' });
  const chkModNav = spawnSync(process.execPath, ['--check', path.join(__dirname, 'interface', 'modules', 'browser.js')], { encoding: 'utf8' });
  ok('interface/app.js, modules/*.js & scene-logique.js valid JS syntax', [chkApp, chkScene, chkModInt, chkModNav].every(c => c.status === 0), chkApp.stderr || chkModInt.stderr || chkModNav.stderr || chkScene.stderr);
}
// ---- agents of one project: one section each, never mixed (2027-01-02) ----
{
  const { agentsDuProjet, agentDeLAction, agentsDeLOnglet, titreDiscussion } = require('./interface/scene-logique.js');
  const ses = (id, title, more = {}) => ({ id, ids: [id], title, label: 'Gemini', displayName: title ? `Gemini \u00b7 ${title}` : 'Gemini', calls: 2, active: 0, idleSec: 5, createdAt: '2027-01-02T10:00:00Z', ...more });
  const trois = [ses('conv-b', 'Serveur', { createdAt: '2027-01-02T10:02:00Z' }), ses('conv-a', 'Menu'), ses('p1', '', { ids: ['p1', 'p2'], label: 'Gemini #2', createdAt: '2027-01-02T10:03:00Z' }), ses('p3', '', { active: 1, label: 'Gemini #1', createdAt: '2027-01-02T10:04:00Z' })];
  const ag = agentsDuProjet(trois);
  ok('agents: one section per conversation, oldest first, unnamed sessions together', ag.map(a => a.nom || a.cle).join('|') === 'Gemini \u00b7 Menu|Gemini \u00b7 Serveur|?gemini', JSON.stringify(ag.map(a => a.cle)));
  ok('agents: an action goes to its own agent', agentDeLAction(ag, 'conv-a') === ag[0] && agentDeLAction(ag, 'p3') === ag[2]);
  ok('agents: an unknown action never joins a named agent', agentDeLAction(ag, 'p9') === ag[2] && agentDeLAction(ag.slice(0, 2), 'p9') === null && agentDeLAction(ag, 'conv-z') === null && agentDeLAction(ag, '') === null);
  ok('agents: one agent, or one left long ago, keeps the single section', agentsDuProjet([ses('conv-a', 'Menu')]).length === 0 && agentsDuProjet([ses('conv-a', 'Menu'), ses('conv-b', 'Serveur', { idleSec: 9999 })]).length === 0);
  ok('agents: the name of a tab is its conversation, not the site', titreDiscussion('Menu mobile - Google Gemini') === 'Menu mobile' && titreDiscussion('Google Gemini') === '' && titreDiscussion('Claude') === '' && titreDiscussion('Plan | Claude') === 'Plan');
  const onglets = [{ id: 'T1', site: 'Gemini', title: 'Menu mobile - Google Gemini' }, { id: 'T2', site: 'Claude', title: 'Menu mobile - Claude' }, { id: 'T3', site: 'AI Studio', title: 'X', session: 'p7' }];
  const gens = [{ id: 'a', client: 'Gemini #2', title: 'menu Mobile' }, { id: 'b', client: 'Claude Code', title: 'Menu mobile' }, { id: 'c', ids: ['c', 'p7'], client: 'AI Studio', title: 'Autre' }, { id: 'd', tabId: 'T2', client: 'Claude', title: 'Reader', idleSec: 9 }, { id: 'e', tabId: 'T2', client: 'Claude', title: 'Reader', active: 1 }];
  const noms = (o, tous = onglets) => agentsDeLOnglet(gens, o, tous).map(a => a.id).join();
  ok('agents: a tab is linked to its agent by its page, by who opened it, or by the title of its chat', noms(onglets[0]) === 'a' && noms(onglets[1]) === 'e,d' && noms(onglets[2]) === 'c', onglets.map(o => noms(o)));
  ok('agents: two tabs with the same chat title are never guessed', noms(onglets[0], [...onglets, { ...onglets[0], id: 'T9' }]) === '' && noms({ id: 'T8', site: 'Gemini', title: 'Google Gemini' }) === '');
}
// ---- texts: what they promise is what the app does (2026-12-31 interface audit) ----
{
  const T = JSON.parse(fs.readFileSync(path.join(__dirname, 'interface', 'textes.json'), 'utf8'));
  const seuls = [['fr', 'en'], ['en', 'fr']].flatMap(([a, b]) => Object.keys(T[a]).filter(k => !(k in T[b])).map(k => `${a}:${k}`));
  ok('texts: every key exists in both languages', seuls.length === 0, seuls.join(' '));
  const dit = (cle, fr, en) => fr.test(T.fr[cle]) && en.test(T.en[cle]);
  ok('texts: a leaked link of a saved project is revoked by deleting and adding it again, not by "Rotate key"',
    dit('inst.desktop_guide', /projet enregistr\u00e9 : supprime-le.*ajoute-le \u00e0 nouveau/, /saved project: delete it.*add it again/));
  ok('texts: closing the window does not claim to stop a project',
    !/fermer cette fen\u00eatre l'arr\u00eate/.test(T.fr['srv.act.simple_started']) && !/closing this window stops/.test(T.en['srv.act.simple_started'])
      && dit('srv.act.simple_started', /sans rien arr\u00eater/, /stops nothing/));
  ok('texts: no warning is promised before the automatic stop', !/[Aa]vertissement/.test(T.fr['cfg.auto_off.help']) && !/[Ww]arns/.test(T.en['cfg.auto_off.help']));
  ok('texts: "allow everything" names forced pushes, git hooks and automatic approvals',
    dit('ui.settings.preset_unrestricted_confirm', /push forc\u00e9.*hooks git.*accept\u00e9es automatiquement/, /forced push.*git hooks.*accepted automatically/));
}
console.log(res.join('\n'));
process.exit(res.some(r => r.startsWith('FAIL')) ? 1 : 0);
