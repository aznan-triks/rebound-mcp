/* global chrome */
'use strict';

const impEl = document.getElementById('imp');
const msgEl = document.getElementById('msg');
const listEl = document.getElementById('list');

function sendBg(msg) {
  return new Promise(resolve => chrome.runtime.sendMessage(msg, resolve));
}

function render(state) {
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

sendBg({ type: 'GET_STATE', autoConnect: true }).then(r => {
  if (r && r.state) render(r.state);
});
