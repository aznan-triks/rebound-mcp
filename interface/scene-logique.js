// Studio live logic (no DOM): line diff, syntax highlighting, visible window.
// Loaded by the page (classic script) and by Node (test-scene.js).
(function (racine) {
  const LCS_MAX = 250000; // shortcut: above this n*m grid size, the changed middle is shown as all-removed then all-added; switch to Myers if needed

  // Line-by-line operations from avant to apres: { type: ' ' | '-' | '+', t, n } (n = 1-based line number in apres).
  function diffLignes(avant, apres) {
    const a = avant === '' ? [] : avant.split('\n'), b = apres === '' ? [] : apres.split('\n');
    let debut = 0; while (debut < a.length && debut < b.length && a[debut] === b[debut]) debut++;
    let fin = 0; while (fin < a.length - debut && fin < b.length - debut && a[a.length - 1 - fin] === b[b.length - 1 - fin]) fin++;
    const ma = a.slice(debut, a.length - fin), mb = b.slice(debut, b.length - fin), milieu = [];
    if (ma.length * mb.length <= LCS_MAX) {
      const L = new Uint32Array((ma.length + 1) * (mb.length + 1)), w = mb.length + 1;
      for (let i = ma.length - 1; i >= 0; i--) for (let j = mb.length - 1; j >= 0; j--)
        L[i * w + j] = ma[i] === mb[j] ? L[(i + 1) * w + j + 1] + 1 : Math.max(L[(i + 1) * w + j], L[i * w + j + 1]);
      let i = 0, j = 0;
      while (i < ma.length || j < mb.length) {
        if (i < ma.length && j < mb.length && ma[i] === mb[j]) { milieu.push([' ', mb[j]]); i++; j++; }
        else if (i < ma.length && (j >= mb.length || L[(i + 1) * w + j] >= L[i * w + j + 1])) milieu.push(['-', ma[i++]]); // removals first
        else milieu.push(['+', mb[j++]]);
      }
    } else { for (const t of ma) milieu.push(['-', t]); for (const t of mb) milieu.push(['+', t]); }
    const ops = []; let n = 0;
    for (const t of b.slice(0, debut)) ops.push({ type: ' ', t, n: ++n });
    for (const [type, t] of milieu) ops.push({ type, t, n: type === '-' ? 0 : ++n });
    for (const t of b.slice(b.length - fin)) ops.push({ type: ' ', t, n: ++n });
    return ops;
  }

  // Keep lines within `autour` of a change; each gap becomes { type: '…', saute }.
  function fenetre(ops, autour) {
    const proche = new Uint8Array(ops.length);
    ops.forEach((o, i) => { if (o.type !== ' ') for (let k = Math.max(0, i - autour); k <= Math.min(ops.length - 1, i + autour); k++) proche[k] = 1; });
    if (!proche.includes(1)) return ops.slice(0, autour * 2);
    const out = []; let trou = 0;
    ops.forEach((o, i) => { if (proche[i]) { if (trou) out.push({ type: '…', saute: trou }); trou = 0; out.push(o); } else trou++; });
    if (trou) out.push({ type: '…', saute: trou });
    return out;
  }

  const MOTS = new Set('function const let var local end then if else elseif for while return import from export class def async await new true false nil null None True False in of do and or not self this try catch except with yield break continue switch case match fn pub use struct impl type interface enum extends implements static readonly private public protected'.split(' '));
  const COMMENTAIRE = { lua: '--', luau: '--', sql: '--', hs: '--', py: '#', sh: '#', ps1: '#', psm1: '#', rb: '#', yml: '#', yaml: '#', toml: '#', r: '#', ini: ';' };
  const echappe = t => t.replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);
  const regexCache = {};
  function jetons(ext) {
    if (ext === 'html' || ext === 'htm' || ext === 'xml' || ext === 'svg') {
      return regexCache._html ||= /(<!--[\s\S]*?(?:-->|$)|<\/?[A-Za-z][\w:-]*|\/?>|"(?:[^"\\]|\\.)*"?|'(?:[^'\\]|\\.)*'?|\b[A-Za-z_:][\w:-]*(?==))/g;
    }
    if (ext === 'css' || ext === 'scss') {
      return regexCache._css ||= /(\/\*[\s\S]*?(?:\*\/|$)|"(?:[^"\\]|\\.)*"?|'(?:[^'\\]|\\.)*'?|#[0-9a-fA-F]{3,8}\b|--[\w-]+|\b\d[\d._]*(?:px|em|rem|%|vh|vw|s|ms|deg|fr)?\b|[A-Za-z-]+(?=\s*:)|@[A-Za-z-]+)/g;
    }
    if (ext === 'json') {
      return regexCache._json ||= /("(?:[^"\\]|\\.)*"\s*(?=:)|"(?:[^"\\]|\\.)*"|\b(?:true|false|null)\b|-?\b\d+(?:\.\d+)?(?:[eE][+-]?\d+)?\b)/g;
    }
    const c = COMMENTAIRE[ext] || '//';
    return regexCache[c] ||= new RegExp(`(${c.replace(/[/]/g, '\\/')}.*$|"(?:[^"\\\\]|\\\\.)*"?|'(?:[^'\\\\]|\\\\.)*'?|\`[^\`]*\`?|\\b\\d[\\d._]*\\b|[A-Za-z_]\\w*)`, 'g');
  }
  // Syntax-highlighted HTML for one line; all text goes through echappe (content comes from AI-edited files).
  const SURLIGNER_MAX_LIGNE = 2000;
  function surligner(ligne, ext) {
    if (!ligne) return '';
    if (ligne.length > SURLIGNER_MAX_LIGNE) return echappe(ligne);
    let out = '', i = 0;
    const isHtml = ext === 'html' || ext === 'htm' || ext === 'xml' || ext === 'svg';
    const isCss = ext === 'css' || ext === 'scss';
    const isJson = ext === 'json';
    for (const m of ligne.matchAll(jetons(ext))) {
      const s = m[0];
      let cls = '';
      if (isHtml) {
        cls = s.startsWith('<!--') ? 'c' : s.startsWith('<') || s.endsWith('>') ? 'k' : /^["']/.test(s) ? 's' : 'n';
      } else if (isCss) {
        cls = s.startsWith('/*') ? 'c' : /^["']/.test(s) ? 's' : /^#|^\d/.test(s) ? 'n' : 'k';
      } else if (isJson) {
        cls = /^"/.test(s) ? (ligne[m.index + s.length] === ':' ? 'k' : 's') : /^-?\d/.test(s) ? 'n' : 'k';
      } else {
        cls = /^["'`]/.test(s) ? 's' : /^\d/.test(s) ? 'n' : MOTS.has(s) ? 'k' : /^[A-Za-z_]/.test(s) ? '' : 'c';
      }
      out += echappe(ligne.slice(i, m.index)) + (cls ? `<span class="${cls}">${echappe(s)}</span>` : echappe(s));
      i = m.index + s.length;
    }
    return out + echappe(ligne.slice(i));
  }

  // Entry page for site preview: shallowest .html, preferring index.html; '' if none.
  function choisirEntree(liste) {
    const pages = liste.filter(c => /\.html?$/i.test(c) && !/(^|\/)(node_modules|\.git)\//.test(c));
    const rang = c => [c.split('/').length, /(^|\/)index\.html?$/i.test(c) ? 0 : 1, c];
    pages.sort((x, y) => { const a = rang(x), b = rang(y); return a[0] - b[0] || a[1] - b[1] || a[2].localeCompare(b[2]); });
    return pages[0] || '';
  }
  // Change markers for scrollbar: position (0 to 1) and kind of each changed line.
  const reperes = types => types.map((t, i) => ({ t, pos: i / Math.max(1, types.length) })).filter(r => r.t === '+' || r.t === '-');

  // Normalize diff operation fields across JS diffLignes ({ type, t }) and Rust pre=1 ({ t, x, h }).
  const opType = o => (o && (o.type || o.t)) || '';
  const opText = o => (!o ? '' : (o.type ? (o.t ?? '') : (o.x ?? o.ligne ?? '')));

  // Compute intra-line changed character spans [start, end) between a removed and added line.
  function diffIntraLigne(avant, apres) {
    if (!avant || !apres || avant === apres || avant.length > SURLIGNER_MAX_LIGNE || apres.length > SURLIGNER_MAX_LIGNE) {
      return { del: [], add: [] };
    }
    const maxLen = Math.max(avant.length, apres.length);
    const tokenize = s => {
      const out = [];
      const re = /[A-Za-z0-9_]+|\s+|[^\sA-Za-z0-9_]+/g;
      let m;
      while ((m = re.exec(s)) !== null) out.push({ s: m[0], a: m.index, b: m.index + m[0].length });
      return out;
    };
    const merge = list => {
      if (list.length < 2) return list;
      const out = [list[0].slice()];
      for (let i = 1; i < list.length; i++) {
        const prev = out[out.length - 1];
        if (list[i][0] <= prev[1]) prev[1] = Math.max(prev[1], list[i][1]);
        else out.push(list[i].slice());
      }
      return out;
    };

    const ta = tokenize(avant), tb = tokenize(apres);
    let del = [], add = [];
    if (ta.length * tb.length <= 2400) {
      const n = ta.length, m = tb.length, w = m + 1;
      const dp = new Uint16Array((n + 1) * w);
      for (let i = n - 1; i >= 0; i--) {
        for (let j = m - 1; j >= 0; j--) {
          dp[i * w + j] = ta[i].s === tb[j].s ? dp[(i + 1) * w + j + 1] + 1 : Math.max(dp[(i + 1) * w + j], dp[i * w + j + 1]);
        }
      }
      let i = 0, j = 0;
      while (i < n || j < m) {
        if (i < n && j < m && ta[i].s === tb[j].s) { i++; j++; }
        else if (i < n && (j >= m || dp[(i + 1) * w + j] >= dp[i * w + j + 1])) { del.push([ta[i].a, ta[i].b]); i++; }
        else { add.push([tb[j].a, tb[j].b]); j++; }
      }
      del = merge(del);
      add = merge(add);
    } else {
      let p = 0;
      while (p < avant.length && p < apres.length && avant[p] === apres[p]) p++;
      let s = 0;
      while (s < avant.length - p && s < apres.length - p && avant[avant.length - 1 - s] === apres[apres.length - 1 - s]) s++;
      if (p < avant.length - s) del.push([p, avant.length - s]);
      if (p < apres.length - s) add.push([p, apres.length - s]);
    }
    const delLen = del.reduce((acc, r) => acc + (r[1] - r[0]), 0);
    const addLen = add.reduce((acc, r) => acc + (r[1] - r[0]), 0);
    const common = Math.min(avant.length - delLen, apres.length - addLen);
    if (common < maxLen * 0.25) return { del: [], add: [] };
    return { del, add };
  }

  // Wrap logical character ranges [start, end) inside syntax-highlighted HTML without breaking tags or entities.
  function marquerPlagesHtml(html, ranges, cls) {
    if (!html || !Array.isArray(ranges) || !ranges.length || !cls) return html || '';
    let out = '', i = 0, pos = 0, rIdx = 0, inMark = false;
    const openMark = () => { if (!inMark) { out += `<span class="${cls}">`; inMark = true; } };
    const closeMark = () => { if (inMark) { out += '</span>'; inMark = false; } };
    while (i < html.length) {
      if (html[i] === '<') {
        const endTag = html.indexOf('>', i);
        if (endTag === -1) { out += html.slice(i); break; }
        const wasMarked = inMark;
        if (wasMarked) closeMark();
        out += html.slice(i, endTag + 1);
        i = endTag + 1;
        if (wasMarked && rIdx < ranges.length && pos >= ranges[rIdx][0] && pos < ranges[rIdx][1]) openMark();
        continue;
      }
      while (rIdx < ranges.length && pos >= ranges[rIdx][1]) { closeMark(); rIdx++; }
      const active = rIdx < ranges.length && pos >= ranges[rIdx][0] && pos < ranges[rIdx][1];
      if (active) openMark();
      else closeMark();

      if (html[i] === '&') {
        const semi = html.indexOf(';', i + 1);
        if (semi !== -1 && semi - i <= 8) {
          out += html.slice(i, semi + 1);
          i = semi + 1;
          pos++;
          continue;
        }
      }
      out += html[i++];
      pos++;
    }
    closeMark();
    return out;
  }

  // Pair contiguous '-' and '+' lines in ops and attach intra-line highlight ranges (_delRanges / _addRanges).
  function enrichirOpsDiffIntra(ops) {
    if (!Array.isArray(ops) || ops.length < 2) return ops;
    let i = 0;
    while (i < ops.length) {
      if (opType(ops[i]) !== '-') { i++; continue; }
      const remStart = i;
      while (i < ops.length && opType(ops[i]) === '-') i++;
      const remEnd = i;
      const addStart = i;
      while (i < ops.length && opType(ops[i]) === '+') i++;
      const addEnd = i;
      const pairs = Math.min(40, remEnd - remStart, addEnd - addStart);
      for (let k = 0; k < pairs; k++) {
        const remOp = ops[remStart + k];
        const addOp = ops[addStart + k];
        const aTxt = opText(remOp), bTxt = opText(addOp);
        if (!aTxt || !bTxt) continue;
        const d = diffIntraLigne(aTxt, bTxt);
        if (d.del.length) remOp._delRanges = d.del;
        if (d.add.length) addOp._addRanges = d.add;
      }
    }
    return ops;
  }

  // Recording format: prefer hardware-accelerated H.264 (avc3 allows window resize without crashing MediaRecorder),
  // avoiding CPU-heavy browser AV1/VP9 that drop frames on screen capture. Bitrate is capped for UI/code content.
  function choisirFilm(supporte, ffmpeg, largeur, hauteur) {
    const H264_AVC3 = 'video/mp4;codecs=avc3.640033', H264_AVC1 = 'video/mp4;codecs=avc1.640033';
    const H264_WEBM = 'video/webm;codecs=h264', VP8 = 'video/webm;codecs=vp8', VP9 = 'video/webm;codecs=vp9';
    const choix = [H264_AVC3, H264_AVC1, H264_WEBM, VP8, VP9, 'video/webm'];
    const type = choix.find(m => supporte(m)) || 'video/webm';
    const pixels = Math.max(1, (largeur || 1920) * (hauteur || 1080));
    const debit = ffmpeg
      ? Math.min(4e6, Math.max(2.5e6, Math.round(pixels * 1.6)))
      : Math.min(2.2e6, Math.max(1e6, Math.round(pixels * 0.9)));
    return { type, ext: type.startsWith('video/mp4') ? 'mp4' : 'webm', debit };
  }

  // ---- Studio animation policy (pure: one policy shared by Solo and Multi) ----
  // vitesse: 0 = instant, 1 = normal, 2 = fast. anime = motion allowed (not reduced-motion). vite = queue is catching up.
  // Above these queue sizes the Studio stops animating and applies events instantly. Multi keeps a shorter queue than Solo
  // (several projects animate at once); the values are the former hard-coded ones, now named in one place.
  const SEUILS_RATTRAPAGE = Object.freeze({ solo: 24, multi: 6 });
  function peutAnimer(anime, vitesse, vite) { return !vite && !!anime && vitesse !== 0; }
  const PROFILS_CURSEUR = Object.freeze({
    solo: Object.freeze({ base: 100, min: 115, max: 280, courtDist: 48, courtMs: 90 }),
    multi: Object.freeze({ base: 95, min: 105, max: 250, courtDist: 44, courtMs: 85 }),
  });
  // Cursor travel time in ms: explicit override wins; short hops while catching up are near-instant; otherwise distance-scaled and clamped.
  function dureeCurseur(dist, { profil = 'solo', vite = false, vitesse = 1, override = 0 } = {}) {
    if (override > 0) return Math.round(override);
    const p = PROFILS_CURSEUR[profil] || PROFILS_CURSEUR.solo;
    if (vite && dist < p.courtDist) return p.courtMs;
    return Math.round(Math.max(p.min, Math.min(p.max, p.base + dist * 0.34)) * (vitesse === 2 ? 0.65 : 1));
  }

  // ---- Studio timeline and event model (pure: shared by Solo and Multi) ----
  // Whether a read event carries file content worth an editor entry.
  function peutPorterContenu(e) {
    if (e.contenu !== undefined || Array.isArray(e.lignesHtml)) return true;
    return e.ok !== false && !e.isDir && (e.outil === 'read_file' || e.outil === 'read_files') && !!e.chemin && e.chemin !== '.';
  }
  // The read-only editor entry for a read event, or null when it carries no content.
  function entreeLecture(e) {
    if (!peutPorterContenu(e)) return null;
    const lh = Array.isArray(e.lignesHtml) ? e.lignesHtml : null;
    return {
      chemin: e.chemin, outil: e.outil || 'read_file',
      avant: null, apres: e.contenu ?? null,
      ops: null, lignesHtml: lh,
      winDebut: lh ? 1 : 0, winFin: lh ? lh.length : 0,
      totalLignes: e.totalLignes || null,
      hasPrev: false, hasMore: !!(lh && e.totalLignes && lh.length < e.totalLignes),
      existe: true, erreur: '', raison: '', changeId: 0, sessionId: e.sessionId || '',
      debut: e.debut || 0, fin: e.fin || 0, plus: 0, moins: 0, etat: 'r'
    };
  }
  // A file read again: new content always comes with its own window, never under the line numbers of the previous one.
  function majEntreeLecture(entree, e) {
    if (entree.etat === 'r') {
      const { lignesHtml, winDebut, winFin, totalLignes, hasPrev, hasMore } = entreeLecture(e) || {};
      if (lignesHtml) Object.assign(entree, { lignesHtml, winDebut, winFin, totalLignes, hasPrev, hasMore });
      if (e.contenu !== undefined) entree.apres = e.contenu;
    }
    if (e.debut) {
      entree.debut = e.debut;
      entree.fin = e.fin || 0;
    }
  }
  // Approximate characters held by one timeline entry.
  function poidsEntree(x) {
    if (!x) return 0;
    let n = 0;
    if (typeof x.avant === 'string') n += x.avant.length;
    if (typeof x.apres === 'string') n += x.apres.length;
    if (Array.isArray(x.lignesHtml)) n += x.lignesHtml.length * 80;
    if (Array.isArray(x.ops)) n += x.ops.length * 90;
    return n;
  }
  // Keep step contents newest first within `budget`; older steps are marked lost, so a replay
  // says so instead of showing the file as it is now.
  function allegerFrise(pas, budget) {
    let total = 0;
    const reecrits = new Set();
    for (let i = pas.length - 1; i >= 0; i--) {
      const p = pas[i];
      if (!p.entree) continue;
      const chemin = p.chemin || p.entree.chemin;
      const cle = (p.port || 0) + '|' + chemin;
      const poids = poidsEntree(p.entree);
      total += poids;
      // Uncaptured content is read from disk on display, so it is only right until the next write.
      const perime = !poids && reecrits.has(cle);
      if (p.type === 'ecrit') reecrits.add(cle);
      if (perime || (total > budget && i < pas.length - 1)) {
        p.chemin = chemin;
        p.entree = null;
        p.perdu = true;
      }
    }
  }
  // Index of the next (sens 1) or previous (sens -1) step matching the filter ('', 'ecrit', 'erreur'), or -1.
  function pasSuivant(liste, depuis, sens, filtre) {
    for (let i = depuis + sens; i >= 0 && i < liste.length; i += sens) {
      const p = liste[i];
      if (!filtre || (filtre === 'ecrit' ? p.type === 'ecrit' : p.ok === false)) return i;
    }
    return -1;
  }
  // Ids of the active changes from `id` on, newest first. Empty when the list starts after `id`, or
  // stops before `dernier` (the newest change seen live): undoing only part of the range would leave
  // the project in a state that never existed.
  function annulablesDepuis(changements, id, dernier = id) {
    if (!id || !changements.some(c => c.id <= id) || !changements.some(c => c.id >= dernier)) return [];
    return changements.filter(c => c.id >= id && !c.annule).map(c => c.id).sort((a, b) => b - a);
  }
  // Agents of one project, one entry per conversation. A session is a pipe: several can carry one
  // chat, so sessions without a title are kept together, apart from the named ones. Fewer than two
  // agents: the project keeps its single section.
  const AGENT_RECENT_SEC = 1800;
  function agentsDuProjet(sessions, recentSec = AGENT_RECENT_SEC) {
    const parCle = new Map();
    for (const s of sessions || []) {
      if (!s || !s.id || !(s.active > 0 || (s.calls > 0 && Number(s.idleSec || 0) < recentSec))) continue;
      const client = String(s.label || s.client || 'Agent').replace(/ #\d+$/, '');
      const cle = s.title ? s.id : '?' + client.toLowerCase();
      const a = parCle.get(cle) || { cle, client, titre: s.title || '', nom: s.title ? (s.displayName || s.title) : '', tabId: s.tabId || '', ids: [], sessions: [], depuis: '' };
      a.ids.push(...(Array.isArray(s.ids) && s.ids.length ? s.ids : [s.id]));
      a.sessions.push(s);
      if (!a.depuis || (s.createdAt && s.createdAt < a.depuis)) a.depuis = s.createdAt || '';
      parCle.set(cle, a);
    }
    if (parCle.size < 2) return [];
    return [...parCle.values()].sort((a, b) => a.depuis < b.depuis ? -1 : a.depuis > b.depuis ? 1 : a.cle < b.cle ? -1 : 1);
  }
  // Whose action it is. One that belongs to no agent on screen goes to the unnamed section when there
  // is only one, else nowhere: never to a named agent.
  function agentDeLAction(agents, sessionId) {
    const a = agents.find(x => x.ids.includes(sessionId));
    if (a) return a;
    const sansNom = agents.filter(x => !x.titre);
    return sessionId && !/^conv-/.test(sessionId) && sansNom.length === 1 ? sansNom[0] : null;
  }

  // The conversation in the title of its tab, without the name of the site; '' when it has none yet.
  function titreDiscussion(titreOnglet) {
    const site = '(?:google\\s+)?(?:gemini|claude|chatgpt|ai studio|deepseek|qwen)(?:\\s+chat)?';
    const titre = String(titreOnglet || '').replace(/[\u200b-\u200f\u202a-\u202e\ufeff]/g, '').replace(new RegExp('\\s*[-\u2013\u2014|]\\s*' + site + '\\s*$', 'i'), '').trim();
    return new RegExp('^(?:' + site + '|new chat|nouvelle (?:discussion|conversation)|untitled.*)$', 'i').test(titre) ? '' : titre;
  }

  // The agents that work from a tab, the last to act first. The page says it itself, or rebound-mcp opened it;
  // else the title of its chat tells, when a single tab of this site bears it.
  function agentsDeLOnglet(agents, onglet, onglets) {
    const cle = titre => titreDiscussion(titre).toLowerCase().replace(/[^\p{L}\p{N}]+/gu, ' ').trim();
    const titre = cle(onglet.title);
    const sessions = a => [a.id, ...(a.ids || [])];
    let siens = agents.filter(a => onglet.session && sessions(a).includes(onglet.session));
    if (!siens.length) siens = agents.filter(a => a.tabId && a.tabId === onglet.id);
    if (!siens.length && titre && onglets.filter(x => x.site === onglet.site && cle(x.title) === titre).length === 1) {
      siens = agents.filter(a => !a.tabId && a.title && cle(a.title) === titre && String(a.client).replace(/ #\d+$/, '') === onglet.site);
    }
    return siens.sort((a, b) => (b.active || 0) - (a.active || 0) || (a.idleSec || 0) - (b.idleSec || 0));
  }

  const api = { agentsDeLOnglet, titreDiscussion, agentsDuProjet, agentDeLAction, peutPorterContenu, entreeLecture, majEntreeLecture, allegerFrise, pasSuivant, annulablesDepuis, diffLignes, fenetre, surligner, echappe, choisirEntree, reperes, choisirFilm, opType, opText, diffIntraLigne, marquerPlagesHtml, enrichirOpsDiffIntra, peutAnimer, dureeCurseur, SEUILS_RATTRAPAGE };
  if (typeof module !== 'undefined') module.exports = api; else racine.SceneLogique = api;
})(this);
