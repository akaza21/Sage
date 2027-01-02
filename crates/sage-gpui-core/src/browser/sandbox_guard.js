// Pre-document JS guard injected into sandboxed HTML artifact previews via CDP
// `Page.addScriptToEvaluateOnNewDocument` as defense-in-depth alongside CSP `sandbox allow-scripts;`,
// `form-action 'none'`, `Fetch.enable` interception, and `--host-resolver-rules`.
(() => {
  'use strict';
  const freeze = (obj, prop, value) => {
    try {
      Object.defineProperty(obj, prop, { value, writable: false, configurable: false });
    } catch (_) {}
  };
  const removeApi = (obj, prop) => {
    if (!obj) return;
    try { delete obj[prop]; } catch (_) {}
    freeze(obj, prop, undefined);
  };
  const blocked = (name) => () => {
    throw new TypeError(name + ' is blocked in sandboxed preview');
  };

  freeze(window, 'open', () => null);
  if (typeof Navigator !== 'undefined' && Navigator.prototype) {
    freeze(Navigator.prototype, 'sendBeacon', () => false);
    removeApi(Navigator.prototype, 'getUserMedia');
    removeApi(Navigator.prototype, 'webkitGetUserMedia');
    removeApi(Navigator.prototype, 'mozGetUserMedia');
  }
  if (typeof MediaDevices !== 'undefined' && MediaDevices.prototype) {
    removeApi(MediaDevices.prototype, 'getUserMedia');
    removeApi(MediaDevices.prototype, 'getDisplayMedia');
  }
  if (typeof navigator !== 'undefined' && navigator.mediaDevices) {
    removeApi(navigator.mediaDevices, 'getUserMedia');
    removeApi(navigator.mediaDevices, 'getDisplayMedia');
  }

  freeze(window, 'fetch', blocked('fetch'));
  freeze(window, 'WebSocket', blocked('WebSocket'));
  freeze(window, 'EventSource', blocked('EventSource'));
  for (const rtc of [
    'RTCPeerConnection', 'webkitRTCPeerConnection', 'mozRTCPeerConnection',
    'RTCDataChannel', 'RTCSessionDescription', 'RTCIceCandidate'
  ]) {
    removeApi(window, rtc);
  }

  const blockFrameAccess = (proto) => {
    if (!proto) return;
    try { Object.defineProperty(proto, 'contentWindow', { get: () => null, configurable: false }); } catch (_) {}
    try { Object.defineProperty(proto, 'contentDocument', { get: () => null, configurable: false }); } catch (_) {}
  };
  if (typeof HTMLIFrameElement !== 'undefined') blockFrameAccess(HTMLIFrameElement.prototype);
  if (typeof HTMLFrameElement !== 'undefined') blockFrameAccess(HTMLFrameElement.prototype);
  if (typeof HTMLObjectElement !== 'undefined') blockFrameAccess(HTMLObjectElement.prototype);
  if (typeof HTMLEmbedElement !== 'undefined') blockFrameAccess(HTMLEmbedElement.prototype);

  const frameTagRe = /<\/?(?:iframe|frame|frameset|object|embed)\b[^>]*>/gi;
  const scrubHtml = (s) => (typeof s === 'string' && frameTagRe.test(s)) ? s.replace(frameTagRe, '') : s;
  if (typeof Element !== 'undefined' && Element.prototype) {
    for (const prop of ['innerHTML', 'outerHTML']) {
      const desc = Object.getOwnPropertyDescriptor(Element.prototype, prop);
      if (desc && typeof desc.set === 'function') {
        try {
          Object.defineProperty(Element.prototype, prop, {
            get: desc.get,
            set(v) { desc.set.call(this, scrubHtml(v == null ? '' : String(v))); },
            configurable: false
          });
        } catch (_) {}
      }
    }
    const origAdj = Element.prototype.insertAdjacentHTML;
    if (typeof origAdj === 'function') {
      freeze(Element.prototype, 'insertAdjacentHTML', function(pos, html) {
        return origAdj.call(this, pos, scrubHtml(String(html)));
      });
    }
  }

  if (typeof Document !== 'undefined' && Document.prototype) {
    const blockedTags = { iframe: 1, frame: 1, frameset: 1, object: 1, embed: 1 };
    const guardCreate = (method, tagIdx) => {
      const orig = Document.prototype[method];
      if (typeof orig !== 'function') return;
      freeze(Document.prototype, method, function(...args) {
        if (typeof args[tagIdx] === 'string' && blockedTags[args[tagIdx].toLowerCase()]) {
          throw new TypeError('child frame elements are blocked in sandboxed preview');
        }
        return orig.apply(this, args);
      });
    };
    guardCreate('createElement', 0);
    guardCreate('createElementNS', 1);
    for (const m of ['write', 'writeln']) {
      const origW = Document.prototype[m];
      if (typeof origW === 'function') {
        freeze(Document.prototype, m, function(...args) {
          return origW.apply(this, args.map((a) => scrubHtml(String(a))));
        });
      }
    }
  }

  if (typeof XMLHttpRequest !== 'undefined' && XMLHttpRequest.prototype) {
    freeze(XMLHttpRequest.prototype, 'open', blocked('XMLHttpRequest'));
  }

  // Synthesize an untrusted cancelable JS SubmitEvent for in-page calculators/filters while
  // keeping CSP `sandbox allow-scripts;` (no `allow-forms`), `form-action 'none'`, and CDP
  // `Fetch.enable` intact so native form navigation stays disabled.
  const fireJsSubmit = (form, submitter) => {
    if (!form || (form.reportValidity && !form.reportValidity())) return;
    const ev = typeof SubmitEvent === 'function'
      ? new SubmitEvent('submit', { bubbles: true, cancelable: true, submitter: submitter || null })
      : new Event('submit', { bubbles: true, cancelable: true });
    form.dispatchEvent(ev);
  };
  if (typeof HTMLFormElement !== 'undefined' && HTMLFormElement.prototype) {
    freeze(HTMLFormElement.prototype, 'submit', () => {});
    freeze(HTMLFormElement.prototype, 'requestSubmit', function(submitter) {
      fireJsSubmit(this, submitter || null);
    });
  }
  window.addEventListener('click', (e) => {
    const btn = e.target && e.target.closest
      ? e.target.closest('button,input[type="submit"],input[type="image"]')
      : null;
    if (!btn || btn.disabled || !btn.form) return;
    const t = (btn.getAttribute('type') || '').toLowerCase();
    if (btn.tagName === 'BUTTON' && t && t !== 'submit') return;
    queueMicrotask(() => {
      if (!e.defaultPrevented) fireJsSubmit(btn.form, btn);
    });
  }, true);
  window.addEventListener('keydown', (e) => {
    const el = e.target;
    if (e.key !== 'Enter' || !el || el.tagName !== 'INPUT' || !el.form) return;
    if (/^(button|checkbox|radio|reset|file|submit|image)$/i.test(el.type || '')) return;
    queueMicrotask(() => {
      if (!e.defaultPrevented) fireJsSubmit(el.form, null);
    });
  }, true);
  window.addEventListener('submit', (e) => {
    e.preventDefault();
  }, false);

  const blockNavClick = (e) => {
    const a = e.target && e.target.closest ? e.target.closest('a[href],area[href]') : null;
    if (!a) return;
    const href = (a.getAttribute('href') || '').trim();
    const target = (a.getAttribute('target') || '').trim().toLowerCase();
    if (!href.startsWith('#') || (target && target !== '_self')) {
      e.preventDefault();
      e.stopImmediatePropagation();
    }
  };
  document.addEventListener('click', blockNavClick, true);
  document.addEventListener('auxclick', blockNavClick, true);
})();
