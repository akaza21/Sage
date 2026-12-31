(() => {
  'use strict';
  const sendRaw = (payload) => {
    try {
      if (typeof window.__sage_host_post !== 'function') return false;
      const text = JSON.stringify(payload);
      if (text.length > 65536) return false;
      window.__sage_host_post(text);
      return true;
    } catch (_) {
      return false;
    }
  };
  let themeListeners = [];
  let updateListeners = [];
  const detectDark = () => {
    try {
      return Boolean(window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches);
    } catch (_) {
      return true;
    }
  };
  let currentTheme = (() => {
    const dark = detectDark();
    return { isDark: dark, scheme: dark ? 'dark' : 'light' };
  })();

  const applyTheme = (dark) => {
    currentTheme = { isDark: Boolean(dark), scheme: dark ? 'dark' : 'light' };
    try {
      document.documentElement.setAttribute('data-sage-theme', currentTheme.scheme);
    } catch (_) {}
    for (const cb of themeListeners) {
      try { cb(currentTheme); } catch (_) {}
    }
    try {
      window.postMessage({
        jsonrpc: '2.0',
        method: 'ui/notifications/host-context-changed',
        params: { theme: currentTheme.scheme },
      }, '*');
    } catch (_) {}
  };

  try {
    const mq = window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)');
    if (mq && typeof mq.addEventListener === 'function') {
      mq.addEventListener('change', (ev) => applyTheme(ev.matches));
    }
  } catch (_) {}

  let lastUpdate = null;
  const applyUpdate = (detail) => {
    lastUpdate = detail;
    for (const cb of updateListeners) {
      try { cb(detail); } catch (_) {}
    }
    try {
      window.postMessage({
        jsonrpc: '2.0',
        method: 'ui/notifications/tool-result',
        params: detail,
      }, '*');
    } catch (_) {}
  };

  const EXPORT_MIMES = new Set([
    'text/plain',
    'text/csv',
    'text/markdown',
    'text/html',
    'application/json',
    'image/svg+xml',
  ]);
  const MAX_EXPORT_BYTES = 48 * 1024;
  const utf8Len = (s) => {
    try { return new TextEncoder().encode(s).length; } catch (_) { return s.length; }
  };

  const api = Object.freeze({
    version: 1,
    getTheme: () => ({ ...currentTheme }),
    onTheme: (cb) => {
      if (typeof cb === 'function' && themeListeners.length < 16) themeListeners.push(cb);
    },
    onUpdate: (cb) => {
      if (typeof cb !== 'function' || updateListeners.length >= 16) return;
      updateListeners.push(cb);
      if (lastUpdate !== null) {
        const snap = lastUpdate;
        queueMicrotask(() => { try { cb(snap); } catch (_) {} });
      }
    },
    requestTheme: () => sendRaw({ type: 'sage:theme-request' }),
    stagePrompt: (text) => {
      if (typeof text !== 'string' || !text.trim()) return false;
      return sendRaw({ type: 'sage:stage-prompt', text: Array.from(text).slice(0, 1000).join('') });
    },
    exportFile: (filename, mime, content) => {
      if (typeof filename !== 'string' || typeof content !== 'string') return false;
      const baseMime = (typeof mime === 'string' ? mime : 'text/plain').trim().toLowerCase().split(';')[0].trim();
      if (!EXPORT_MIMES.has(baseMime)) {
        sendRaw({ type: 'sage:export-refused', message: 'This page offered a blocked file type.' });
        return false;
      }
      const bytes = utf8Len(content);
      if (bytes > MAX_EXPORT_BYTES) {
        const kb = Math.ceil(bytes / 1024);
        sendRaw({ type: 'sage:export-refused', message: `This page offered a file that is too large (${kb} KB, limit 48 KB).` });
        return false;
      }
      return sendRaw({
        type: 'sage:export',
        filename: filename.slice(0, 128),
        mime: baseMime,
        content,
      });
    },
    notifyMediaError: (message) =>
      sendRaw({ type: 'sage:media-error', message: String(message || '').slice(0, 300) }),
  });

  const receiveHost = (raw) => {
    try {
      const msg = typeof raw === 'string' ? JSON.parse(raw) : raw;
      if (!msg || typeof msg !== 'object') return;
      if (msg.type === 'sage:theme') {
        applyTheme(Boolean(msg.isDark));
      } else if (msg.type === 'sage:update') {
        applyUpdate(msg.detail || {});
      } else if (msg.jsonrpc === '2.0' && msg.id != null && (msg.result != null || msg.error != null)) {
        window.postMessage(msg, '*');
      }
    } catch (_) {}
  };

  try {
    Object.defineProperty(window, 'sage', { value: api, writable: false, configurable: false });
    Object.defineProperty(window, '__sage_receive_host', { value: receiveHost, writable: false, configurable: false });
  } catch (_) {}

  window.addEventListener('message', (ev) => {
    const data = ev && ev.data;
    if (!data || typeof data !== 'object' || data.jsonrpc !== '2.0') return;
    if (data.method === 'ui/initialize' || data.method === 'ui/message') {
      sendRaw(data);
    }
  });
})();
