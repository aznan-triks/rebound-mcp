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
    const nm = document.createElement('strong');
    nm.textContent = p.name;
    const st = document.createElement('span');
    st.className = p.connected ? 'ok' : 'err';
    st.textContent = p.connected ? `${p.toolCount} tools` : (p.lastError ? 'Offline' : 'Disconnected');
    row.append(nm, st);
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
