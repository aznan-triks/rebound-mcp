/* global chrome */
'use strict';

const impEl = document.getElementById('imp');
const msgEl = document.getElementById('msg');
const listEl = document.getElementById('list');
const verEl = document.getElementById('ext-ver');
const updBar = document.getElementById('upd-bar');
const updTxt = document.getElementById('upd-txt');
const btnReloadExt = document.getElementById('btn-reload-ext');

try {
  const v = chrome.runtime && chrome.runtime.getManifest && chrome.runtime.getManifest().version;
  if (verEl && v) verEl.textContent = `v${v}`;
} catch { /* ignore */ }

if (btnReloadExt) {
  btnReloadExt.addEventListener('click', () => {
    sendBg({ type: 'RELOAD_EXTENSION' });
    window.close();
  });
}

function sendBg(msg) {
  return new Promise(resolve => chrome.runtime.sendMessage(msg, resolve));
}

function render(state) {
  if (updBar && updTxt && state && state.extUpdate) {
    const u = state.extUpdate;
    if (u.needsManualUpdate && u.availableVersion && u.availableVersion !== u.runningVersion) {
      updTxt.textContent = `v${u.availableVersion} ready (re-select synced folder or reload)`;
      updBar.hidden = false;
    } else {
      updBar.hidden = true;
    }
  }
  listEl.replaceChildren();
  const projs = (state && state.projects) || [];
  if (!projs.length) {
    const p = document.createElement('p');
    p.textContent = 'No project connected yet.';
    listEl.append(p);
    return;
  }
  for (const p of projs) {
    const row = document.createElement('div');
    row.className = 'item';
    const left = document.createElement('div');
    left.className = 'item-left';
    const ico = document.createElement('img');
    ico.className = 'item-ico';
    ico.src = p.iconDataUrl || 'icon.png';
    ico.alt = '';
    ico.width = 18;
    ico.height = 18;
    ico.onerror = () => { ico.onerror = null; ico.src = 'icon.png'; };
    const nm = document.createElement('strong');
    nm.className = 'item-name';
    nm.textContent = p.name;
    left.append(ico, nm);
    const st = document.createElement('span');
    st.className = p.connected ? 'ok' : 'err';
    st.textContent = p.connected ? `${p.toolCount} tools` : (p.lastError ? 'Offline' : 'Disconnected');
    row.append(left, st);
    listEl.append(row);
  }
}

document.getElementById('btn-import').addEventListener('click', async () => {
  const rawText = impEl.value.trim();
  if (!rawText) return;
  msgEl.textContent = 'Connecting...';
  const r = await sendBg({ type: 'IMPORT_BUNDLE', rawText });
  if (r && r.ok) {
    impEl.value = '';
    msgEl.textContent = `Connected ${r.importedCount} project(s). Open aistudio.google.com!`;
    render(r.state);
  } else {
    msgEl.textContent = (r && r.error) || 'Connection failed.';
  }
});

document.getElementById('btn-open').addEventListener('click', () => {
  chrome.tabs.create({ url: 'https://aistudio.google.com/prompts/new_chat' });
});

// The tab in front, seen and used in the Browser tab of rebound-mcp once switched on here. Offered only when
// rebound-mcp answers that it is in this tab.
const btnShow = document.getElementById('btn-show');
btnShow.hidden = true;
chrome.tabs.query({ active: true, currentWindow: true }, ([tab] = []) => {
  if (!tab || !/^https?:/.test(tab.url || '') || /Firefox\//.test(navigator.userAgent)) return;
  let shown = false;
  const ask = async on => {
    const r = await sendBg({ type: 'SHOW_IN_REBOUND', on, tab: { url: tab.url, title: tab.title } });
    if (on === undefined) btnShow.hidden = !(r && r.ok);
    if (r && r.ok) shown = r.shown;
    else if (on !== undefined) msgEl.textContent = (r && r.error) || 'rebound-mcp is not running.';
    btnShow.textContent = shown ? 'Stop showing this tab in rebound-mcp' : 'Show this tab in rebound-mcp';
    btnShow.setAttribute('aria-pressed', String(shown));
    btnShow.classList.toggle('primary', shown);
  };
  btnShow.addEventListener('click', () => ask(!shown));
  ask();
});

sendBg({ type: 'GET_STATE', autoConnect: true }).then(r => {
  if (r && r.state) render(r.state);
});
