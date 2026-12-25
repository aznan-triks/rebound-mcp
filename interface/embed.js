/*!
 * rebound-mcp Modular Embed SDK & Web Component (<rebound-widget>)
 * Drop into any dashboard, homepage, internal portal, or personal site:
 *   <script src="http://127.0.0.1:9490/embed.js" defer></script>
 *   <rebound-widget widget="editor" project="my-app" chrome="none" bg="transparent" auto-resize></rebound-widget>
 *
 * Sync multiple independent widgets together via the `group` attribute:
 *   <rebound-widget widget="tree" project="my-app" group="dev"></rebound-widget>
 *   <rebound-widget widget="editor" project="my-app" group="dev"></rebound-widget>
 *   <rebound-widget widget="terminal" project="my-app" group="dev"></rebound-widget>
 */
(function (global) {
  'use strict';

  const WIDGET_IDS = [
    'full', 'studio', 'editor', 'terminal', 'tree', 'preview',
    'activity', 'changes', 'live-strip', 'projects', 'kpis',
    'permissions', 'calls', 'multi', 'doctor',
  ];

  const DEFAULT_ORIGIN = (() => {
    try {
      const s = document.currentScript;
      if (s && s.src) return new URL(s.src, location.href).origin;
    } catch {}
    return location.origin;
  })();

  const registry = new Set();

  function cleanBase(src) {
    const raw = (src || DEFAULT_ORIGIN || '').trim();
    return raw.replace(/\/+$/, '');
  }

  function buildUrl(opts = {}) {
    const base = cleanBase(opts.src || opts.baseUrl);
    const p = new URLSearchParams();
    p.set('embed', '1');
    if (opts.token) p.set('t', String(opts.token));
    if (opts.modules && String(opts.modules).trim()) {
      p.set('modules', String(opts.modules).trim());
    } else if (opts.widget && String(opts.widget).trim()) {
      p.set('widget', String(opts.widget).trim());
    } else {
      p.set('widget', 'studio');
    }
    const directKeys = [
      'project', 'instance', 'theme', 'lang', 'density', 'chrome',
      'bg', 'accent', 'radius', 'padding', 'panes', 'layout', 'poll', 'group',
    ];
    for (const k of directKeys) {
      if (opts[k] !== undefined && opts[k] !== null && String(opts[k]).trim() !== '') {
        p.set(k, String(opts[k]).trim());
      }
    }
    if (opts.readonly === true || opts.readonly === '1' || opts.readonly === 'true') {
      p.set('readonly', '1');
    }
    return `${base}/?${p.toString()}`;
  }

  function postToFrame(iframe, targetOrigin, msg) {
    try {
      if (iframe && iframe.contentWindow) {
        iframe.contentWindow.postMessage(msg, targetOrigin || '*');
      }
    } catch {}
  }

  function broadcastGroup(senderEntry, msg) {
    const g = senderEntry && senderEntry.group;
    if (!g) return;
    for (const entry of registry) {
      if (entry === senderEntry || entry.group !== g) continue;
      postToFrame(entry.iframe, entry.origin, msg);
    }
  }

  window.addEventListener('message', ev => {
    const data = ev && ev.data;
    if (!data || typeof data !== 'object' || typeof data.type !== 'string' || !data.type.startsWith('rebound:')) {
      return;
    }
    for (const entry of registry) {
      if (!entry.iframe || ev.source !== entry.iframe.contentWindow) continue;
      if (entry.origin && entry.origin !== '*' && ev.origin !== entry.origin) continue;

      if (data.type === 'rebound:resize' && entry.autoResize && typeof data.height === 'number' && data.height > 40) {
        let h = Math.ceil(data.height);
        if (entry.minHeight > 0) h = Math.max(entry.minHeight, h);
        if (entry.maxHeight > 0) h = Math.min(entry.maxHeight, h);
        entry.iframe.style.height = `${h}px`;
      }
      if (data.type === 'rebound:file-select' && data.path) {
        broadcastGroup(entry, { type: 'rebound:open-file', path: data.path, port: data.port || 0 });
      }
      if (data.type === 'rebound:project-change' && (data.project || data.port)) {
        broadcastGroup(entry, { type: 'rebound:set-project', project: data.project || '', port: data.port || 0 });
      }
      if (entry.onEvent) {
        try { entry.onEvent(data.type, data); } catch {}
      }
      if (entry.hostEl) {
        entry.hostEl.dispatchEvent(new CustomEvent(data.type, { detail: data, bubbles: true, composed: true }));
      }
      break;
    }
  });

  function mount(container, opts = {}) {
    const host = typeof container === 'string' ? document.querySelector(container) : container;
    if (!host) throw new Error('ReboundEmbed.mount: container not found');
    const url = buildUrl(opts);
    let origin = '*';
    try { origin = new URL(url, location.href).origin; } catch {}

    const iframe = document.createElement('iframe');
    iframe.src = url;
    iframe.title = opts.title || `rebound-mcp (${opts.modules || opts.widget || 'studio'})`;
    iframe.setAttribute('allow', 'clipboard-write');
    iframe.setAttribute('loading', opts.loading || 'lazy');
    iframe.style.width = opts.width || '100%';
    iframe.style.height = opts.height || (opts.widget === 'live-strip' ? '56px' : '420px');
    iframe.style.border = '0';
    iframe.style.display = 'block';
    iframe.style.background = opts.bg === 'transparent' ? 'transparent' : '';
    if (opts.radius) iframe.style.borderRadius = opts.radius;

    host.replaceChildren(iframe);

    const entry = {
      iframe,
      origin,
      hostEl: host,
      group: opts.group ? String(opts.group).trim() : '',
      autoResize: Boolean(opts.autoResize),
      minHeight: Number(opts.minHeight || 0),
      maxHeight: Number(opts.maxHeight || 0),
      onEvent: typeof opts.onEvent === 'function' ? opts.onEvent : null,
    };
    registry.add(entry);

    let curOpts = { ...opts };
    const ctrl = {
      iframe,
      url,
      setProject(projectOrPort) {
        const msg = typeof projectOrPort === 'number'
          ? { type: 'rebound:set-project', port: projectOrPort }
          : { type: 'rebound:set-project', project: String(projectOrPort || '') };
        postToFrame(iframe, entry.origin, msg);
      },
      openFile(filePath) {
        postToFrame(iframe, entry.origin, { type: 'rebound:open-file', path: String(filePath || '') });
      },
      setTheme(theme) {
        postToFrame(iframe, entry.origin, { type: 'rebound:set-theme', theme: String(theme || '') });
      },
      setLang(lang) {
        postToFrame(iframe, entry.origin, { type: 'rebound:set-lang', lang: String(lang || '') });
      },
      setPanes(panes) {
        postToFrame(iframe, entry.origin, { type: 'rebound:set-panes', panes });
      },
      setWidget(nextOpts = {}) {
        const patch = nextOpts && typeof nextOpts === 'object' ? { ...nextOpts } : {};
        if (patch.widget && !patch.modules) patch.modules = '';
        else if (patch.modules && !patch.widget) patch.widget = '';
        curOpts = { ...curOpts, ...patch };
        const nextUrl = buildUrl(curOpts);
        try { entry.origin = new URL(nextUrl, location.href).origin; } catch {}
        if (patch.group !== undefined) entry.group = patch.group ? String(patch.group).trim() : '';
        if (patch.autoResize !== undefined) entry.autoResize = Boolean(patch.autoResize);
        if (patch.minHeight !== undefined) entry.minHeight = Number(patch.minHeight || 0);
        if (patch.maxHeight !== undefined) entry.maxHeight = Number(patch.maxHeight || 0);
        if (patch.width !== undefined) iframe.style.width = patch.width || '100%';
        if (patch.height !== undefined) iframe.style.height = patch.height || (curOpts.widget === 'live-strip' ? '56px' : '420px');
        if (patch.bg !== undefined) iframe.style.background = curOpts.bg === 'transparent' ? 'transparent' : '';
        ctrl.url = nextUrl;
        iframe.src = nextUrl;
      },
      destroy() {
        registry.delete(entry);
        iframe.remove();
      },
    };
    return ctrl;
  }

  async function fetchSummary(baseUrl, token, project) {
    const base = cleanBase(baseUrl);
    const p = new URLSearchParams();
    if (project) p.set('project', String(project));
    const headers = {};
    if (token) headers['X-Token'] = String(token);
    const qs = p.toString();
    const res = await fetch(`${base}/api/widgets/summary${qs ? '?' + qs : ''}`, { headers });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    return res.json();
  }

  function subscribe(baseUrl, token, handlers = {}, opts = {}) {
    const base = cleanBase(baseUrl);
    const p = new URLSearchParams();
    if (token) p.set('t', String(token));
    if (opts.project) p.set('project', String(opts.project));
    if (opts.interval) p.set('interval', String(opts.interval));
    const es = new EventSource(`${base}/api/events?${p.toString()}`);
    if (typeof handlers.onSummary === 'function') {
      es.addEventListener('summary', ev => {
        try { handlers.onSummary(JSON.parse(ev.data)); } catch {}
      });
    }
    if (typeof handlers.onError === 'function') {
      es.addEventListener('error', handlers.onError);
    }
    return {
      source: es,
      close() { es.close(); },
    };
  }

  if (typeof global.HTMLElement !== 'undefined' && global.customElements && !global.customElements.get('rebound-widget')) {
    const ATTRS = [
      'src', 'token', 'widget', 'modules', 'project', 'instance',
      'theme', 'lang', 'density', 'chrome', 'bg', 'accent', 'radius',
      'padding', 'readonly', 'panes', 'layout', 'poll', 'group',
      'width', 'height', 'auto-resize', 'min-height', 'max-height',
    ];
    class ReboundWidgetElement extends global.HTMLElement {
      static get observedAttributes() { return ATTRS; }
      constructor() {
        super();
        this._ctrl = null;
        this._renderTimer = null;
      }
      connectedCallback() {
        if (!this.style.display) this.style.display = 'block';
        this._scheduleMount();
      }
      disconnectedCallback() {
        if (this._renderTimer) { clearTimeout(this._renderTimer); this._renderTimer = null; }
        if (this._ctrl) { this._ctrl.destroy(); this._ctrl = null; }
      }
      attributeChangedCallback() {
        if (this.isConnected) this._scheduleMount();
      }
      _scheduleMount() {
        if (this._renderTimer) clearTimeout(this._renderTimer);
        this._renderTimer = setTimeout(() => {
          this._renderTimer = null;
          this._mountNow();
        }, 0);
      }
      _readOpts() {
        const g = a => this.getAttribute(a);
        return {
          src: g('src') || DEFAULT_ORIGIN,
          token: g('token') || '',
          widget: g('widget') || '',
          modules: g('modules') || '',
          project: g('project') || '',
          instance: g('instance') || '',
          theme: g('theme') || '',
          lang: g('lang') || '',
          density: g('density') || '',
          chrome: g('chrome') || '',
          bg: g('bg') || '',
          accent: g('accent') || '',
          radius: g('radius') || '',
          padding: g('padding') || '',
          readonly: this.hasAttribute('readonly') && g('readonly') !== '0' && g('readonly') !== 'false',
          panes: g('panes') || '',
          layout: g('layout') || '',
          poll: g('poll') || '',
          group: g('group') || '',
          width: g('width') || '100%',
          height: g('height') || (g('widget') === 'live-strip' ? '56px' : '420px'),
          autoResize: this.hasAttribute('auto-resize'),
          minHeight: Number(g('min-height') || 0),
          maxHeight: Number(g('max-height') || 0),
        };
      }
      _mountNow() {
        if (this._ctrl) { this._ctrl.destroy(); this._ctrl = null; }
        this._ctrl = mount(this, this._readOpts());
      }
      setProject(v) { if (this._ctrl) this._ctrl.setProject(v); }
      openFile(p) { if (this._ctrl) this._ctrl.openFile(p); }
      setTheme(t) { if (this._ctrl) this._ctrl.setTheme(t); }
      setLang(l) { if (this._ctrl) this._ctrl.setLang(l); }
      setPanes(p) { if (this._ctrl) this._ctrl.setPanes(p); }
    }
    global.customElements.define('rebound-widget', ReboundWidgetElement);
  }

  global.ReboundEmbed = {
    WIDGETS: WIDGET_IDS,
    buildUrl,
    mount,
    fetchSummary,
    subscribe,
  };
})(typeof window !== 'undefined' ? window : globalThis);
