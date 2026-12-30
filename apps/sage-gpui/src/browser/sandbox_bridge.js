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
  let currentTheme = { isDark: true, scheme: 'dark' };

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

  const applyUpdate = (detail) => {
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

  const api = Object.freeze({
    version: 1,
    getTheme: () => ({ ...currentTheme }),
    onTheme: (cb) => {
      if (typeof cb === 'function' && themeListeners.length < 16) themeListeners.push(cb);
    },
    onUpdate: (cb) => {
      if (typeof cb === 'function' && updateListeners.length < 16) updateListeners.push(cb);
    },
    requestTheme: () => sendRaw({ type: 'sage:theme-request' }),
    reportHeight: (heightPx) => {
      const h = Number(heightPx);
      if (!Number.isFinite(h)) return false;
      return sendRaw({ type: 'sage:resize', height: h });
    },
    stagePrompt: (text) => {
      if (typeof text !== 'string' || !text.trim()) return false;
      return sendRaw({ type: 'sage:stage-prompt', text: text.slice(0, 4000) });
    },
    exportFile: (filename, mime, content) => {
      if (typeof filename !== 'string' || typeof content !== 'string') return false;
      return sendRaw({
        type: 'sage:export',
        filename: filename.slice(0, 128),
        mime: typeof mime === 'string' ? mime : 'text/plain',
        content,
      });
    },
    setReadOnlyState: (state) => sendRaw({ type: 'sage:state', state }),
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
      } else if (msg.jsonrpc === '2.0' && msg.id != null && msg.result) {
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
    if (data.method === 'ui/initialize' || data.method === 'ui/message' || data.method === 'ui/notifications/size-changed') {
      sendRaw(data);
    }
  });
})();
