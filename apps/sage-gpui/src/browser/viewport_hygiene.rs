//! Pure viewport sizing, CDP `prefers-color-scheme` emulation, and prompt URL hygiene helpers.

use serde_json::{Value, json};
use url::Url;

const MIN_VIEWPORT_PX: f64 = 240.0;
const MAX_VIEWPORT_PX: f64 = 2560.0;
const MAX_PHYSICAL_PX: f64 = 4096.0;
const RESIZE_SYNC_THRESHOLD_PX: u32 = 4;
pub const HOVER_MOVE_INTERVAL_MS: u128 = 36;

pub fn should_forward_hover_move(
    visible: bool,
    frozen: bool,
    has_worker: bool,
    blocked: bool,
    elapsed_ms: Option<u128>,
) -> bool {
    visible
        && !frozen
        && has_worker
        && !blocked
        && elapsed_ms.is_none_or(|ms| ms >= HOVER_MOVE_INTERVAL_MS)
}

/// Physical-pixel-exact CDP viewport metrics (`EE5`).
///
/// Chromium lays out the page in CSS pixels (`css_width × css_height = logical / zoom`),
/// rasterizes at `device_scale = display_scale * zoom`, and captures at exact pane physical
/// pixels (`physical_width × physical_height = logical * display_scale`) so GPUI draws 1:1
/// with zero resampling blur at every DPI and zoom level.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhysicalViewport {
    pub css_width: u32,
    pub css_height: u32,
    pub device_scale: f64,
    pub physical_width: u32,
    pub physical_height: u32,
    pub display_scale: f64,
    pub zoom: f64,
}

impl PhysicalViewport {
    /// Derives capped physical frame dimensions from CSS viewport dimensions and device scale.
    /// Single source of truth shared by `compute_physical_browser_viewport`, `Page.captureScreenshot`,
    /// `Page.startScreencast`, and screencast frame validation (`W55-P2-3`).
    pub fn from_css_and_scale(css_width: u32, css_height: u32, device_scale: f64) -> Self {
        let css_w = css_width.max(1);
        let css_h = css_height.max(1);
        let dsf = if device_scale.is_finite() && device_scale > 0.0 {
            device_scale.clamp(0.5, 4.0)
        } else {
            1.0
        };
        let raw_w = f64::from(css_w) * dsf;
        let raw_h = f64::from(css_h) * dsf;
        let cap = (MAX_PHYSICAL_PX / raw_w.max(raw_h)).min(1.0);
        Self {
            css_width: css_w,
            css_height: css_h,
            device_scale: dsf,
            physical_width: (raw_w * cap)
                .round()
                .clamp(MIN_VIEWPORT_PX, MAX_PHYSICAL_PX) as u32,
            physical_height: (raw_h * cap)
                .round()
                .clamp(MIN_VIEWPORT_PX, MAX_PHYSICAL_PX) as u32,
            display_scale: dsf,
            zoom: 1.0,
        }
    }

    /// Returns the `Page.captureScreenshot` `clip.scale` factor honoring the 4096 physical cap.
    pub fn clip_scale(&self) -> f64 {
        let raw_max = (f64::from(self.css_width) * self.device_scale)
            .max(f64::from(self.css_height) * self.device_scale);
        (MAX_PHYSICAL_PX / raw_max.max(1.0)).min(1.0)
    }
}

/// Computes physical-pixel-exact CDP viewport metrics for the live browser preview (`EE5`).
pub fn compute_physical_browser_viewport(
    is_desktop: bool,
    preset_dims: (u32, u32),
    container_px: Option<(f32, f32)>,
    zoom_pct: u32,
    display_scale: f64,
) -> PhysicalViewport {
    let dpr = if display_scale.is_finite() && display_scale > 0.0 {
        display_scale.clamp(1.0, 4.0)
    } else {
        1.0
    };
    let (base_w, base_h) = if is_desktop
        && let Some((cw, ch)) = container_px
        && cw.is_finite()
        && ch.is_finite()
        && cw >= 160.0
        && ch >= 160.0
    {
        (
            f64::from(cw)
                .floor()
                .clamp(MIN_VIEWPORT_PX, MAX_VIEWPORT_PX) as u32,
            f64::from(ch)
                .floor()
                .clamp(MIN_VIEWPORT_PX, MAX_VIEWPORT_PX) as u32,
        )
    } else {
        preset_dims
    };
    let zoom = (f64::from(zoom_pct) / 100.0).clamp(0.5, 2.0);
    let device_scale = (dpr * zoom).clamp(0.5, 4.0);
    let css_width = (f64::from(base_w) / zoom)
        .round()
        .clamp(MIN_VIEWPORT_PX, MAX_PHYSICAL_PX) as u32;
    let css_height = (f64::from(base_h) / zoom)
        .round()
        .clamp(MIN_VIEWPORT_PX, MAX_PHYSICAL_PX) as u32;
    let mut vp = PhysicalViewport::from_css_and_scale(css_width, css_height, device_scale);
    vp.display_scale = dpr;
    vp.zoom = zoom;
    vp
}

/// Returns `true` when the desktop preview viewport changed enough to warrant a CDP resize.
pub fn desktop_viewport_needs_sync(last: Option<(u32, u32)>, next: (u32, u32)) -> bool {
    match last {
        None => true,
        Some((lw, lh)) => {
            lw.abs_diff(next.0) >= RESIZE_SYNC_THRESHOLD_PX
                || lh.abs_diff(next.1) >= RESIZE_SYNC_THRESHOLD_PX
        }
    }
}

/// Returns the CSS `prefers-color-scheme` media feature value matching Sage's active theme.
pub const fn prefers_color_scheme_value(dark: bool) -> &'static str {
    if dark { "dark" } else { "light" }
}

/// Builds the exact CDP `Emulation.setEmulatedMedia` parameter payload for Light/Dark sync.
pub fn emulated_color_scheme_params(dark: bool) -> Value {
    json!({
        "features": [{
            "name": "prefers-color-scheme",
            "value": prefers_color_scheme_value(dark),
        }]
    })
}

/// Clears userinfo and strips sensitive query parameters in place while preserving remaining
/// query encoding verbatim (shared by `sanitize_url_for_prompt` and `sanitize_history_url`).
pub(super) fn strip_sensitive_query(parsed: &mut Url) {
    let _ = parsed.set_username("");
    let _ = parsed.set_password(None);
    let Some(raw_q) = parsed.query().map(str::to_owned) else {
        return;
    };
    let mut stripped = false;
    let kept: Vec<&str> = raw_q
        .split('&')
        .filter(|seg| {
            let raw_key = seg.split('=').next().unwrap_or("");
            let decoded = url::form_urlencoded::parse(raw_key.as_bytes())
                .next()
                .map(|(k, _)| k.into_owned())
                .unwrap_or_else(|| raw_key.to_owned());
            if is_sensitive_param_key(&decoded) {
                stripped = true;
                false
            } else {
                true
            }
        })
        .collect();
    if stripped {
        let joined = kept.join("&");
        parsed.set_query((!joined.is_empty()).then_some(joined.as_str()));
    }
}

/// Strips userinfo and sensitive query/fragment parameters (`token`, `key`, `secret`, `auth`,
/// `code`, passwords, sessions, signatures) before interpolating a browser URL into agent prompts.
pub fn sanitize_url_for_prompt(raw: &str) -> String {
    let trimmed = raw.trim();
    let Ok(mut parsed) = Url::parse(trimmed) else {
        return trimmed
            .split(['?', '#'])
            .next()
            .unwrap_or(trimmed)
            .to_owned();
    };
    strip_sensitive_query(&mut parsed);
    if let Some(frag) = parsed.fragment()
        && fragment_has_sensitive_param(frag)
    {
        parsed.set_fragment(None);
    }
    parsed.to_string()
}

/// Strips fragment (`#...`), userinfo, and sensitive query parameters, and caps byte length
/// before persisting a browser tab URL to SQLite (`W9`/`P2-7`).
pub fn sanitize_url_for_persistence(raw: &str, max_bytes: usize) -> String {
    let cleaned = sanitize_url_for_prompt(raw);
    let no_frag = cleaned.split('#').next().unwrap_or(&cleaned);
    let mut end = max_bytes.min(no_frag.len());
    while !no_frag.is_char_boundary(end) {
        end -= 1;
    }
    no_frag[..end].to_owned()
}

const BENIGN_PARAM_KEYS: &[&str] = &[
    "country_code",
    "language_code",
    "currency_code",
    "postal_code",
    "zip_code",
    "sort_key",
];

const EXACT_SENSITIVE_PARAM_KEYS: &[&str] = &["state", "nonce"];

const SEGMENT_SENSITIVE_PARAM_KEYS: &[&str] = &[
    "code",
    "key",
    "token",
    "apikey",
    "secret",
    "auth",
    "authorization",
    "password",
    "passwd",
    "pwd",
    "jwt",
    "session",
    "sid",
    "sig",
    "signature",
    "credential",
    "credentials",
    "bearer",
    "cookie",
    "oauth",
    "ticket",
];

pub(super) fn is_sensitive_param_key(key: &str) -> bool {
    let lower = key.trim().to_ascii_lowercase();
    if lower.is_empty() || BENIGN_PARAM_KEYS.contains(&lower.as_str()) {
        return false;
    }
    EXACT_SENSITIVE_PARAM_KEYS.contains(&lower.as_str())
        || SEGMENT_SENSITIVE_PARAM_KEYS.contains(&lower.as_str())
        || lower
            .split(['_', '-', '.', '[', ']'])
            .any(|seg| SEGMENT_SENSITIVE_PARAM_KEYS.contains(&seg))
        || ["token", "secret", "password", "sessionid", "apikey"]
            .iter()
            .any(|needle| lower.contains(needle))
}

fn fragment_has_sensitive_param(fragment: &str) -> bool {
    let trimmed = fragment.trim_start_matches('?');
    trimmed.split('&').any(|part| {
        part.split_once('=')
            .is_some_and(|(k, _)| is_sensitive_param_key(k))
    })
}

/// One persisted open annotation mark synced into a sandboxed HTML artifact DOM.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SandboxAnnotationMark {
    pub id: String,
    pub quote: String,
    pub comment: String,
    pub meta: String,
    pub occurrence: usize,
}

/// Isolation config for a locked-down HTML artifact preview browser context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactSandboxConfig {
    pub allowed_url: String,
    pub auth_token: String,
}

/// Operating mode of a `BrowserPane`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum BrowserPaneMode {
    #[default]
    Standard,
    ArtifactSandbox(ArtifactSandboxConfig),
}

impl BrowserPaneMode {
    pub fn sandbox_config(&self) -> Option<&ArtifactSandboxConfig> {
        match self {
            Self::Standard => None,
            Self::ArtifactSandbox(cfg) => Some(cfg),
        }
    }

    pub fn is_artifact_sandbox(&self) -> bool {
        matches!(self, Self::ArtifactSandbox(_))
    }

    pub fn allows_navigation_to(&self, normalized_url: &str) -> bool {
        match self {
            Self::Standard => true,
            Self::ArtifactSandbox(cfg) => cfg.allowed_url == normalized_url,
        }
    }
}

/// Pre-document JS guard injected into sandboxed HTML artifact previews via CDP
/// `Page.addScriptToEvaluateOnNewDocument` as defense-in-depth alongside CSP `sandbox`,
/// `Fetch.enable` interception, and `--host-resolver-rules`.
pub const ARTIFACT_SANDBOX_GUARD_JS: &str = r#"(() => {
  'use strict';
  const freeze = (obj, prop, value) => {
    try { Object.defineProperty(obj, prop, { value, writable: false, configurable: false }); } catch (_) {}
  };
  const removeApi = (obj, prop) => {
    if (!obj) return;
    try { delete obj[prop]; } catch (_) {}
    freeze(obj, prop, undefined);
  };
  const blocked = (name) => () => { throw new TypeError(name + ' is blocked in sandboxed preview'); };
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
    const origCreate = Document.prototype.createElement;
    if (typeof origCreate === 'function') {
      freeze(Document.prototype, 'createElement', function(tag, opts) {
        if (typeof tag === 'string' && blockedTags[tag.toLowerCase()]) {
          throw new TypeError('child frame elements are blocked in sandboxed preview');
        }
        return origCreate.call(this, tag, opts);
      });
    }
    const origCreateNS = Document.prototype.createElementNS;
    if (typeof origCreateNS === 'function') {
      freeze(Document.prototype, 'createElementNS', function(ns, tag, opts) {
        if (typeof tag === 'string' && blockedTags[tag.toLowerCase()]) {
          throw new TypeError('child frame elements are blocked in sandboxed preview');
        }
        return origCreateNS.call(this, ns, tag, opts);
      });
    }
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
  const fireJsSubmit = (f, s) => { if (f && (!f.reportValidity || f.reportValidity())) f.dispatchEvent(typeof SubmitEvent === 'function' ? new SubmitEvent('submit', { bubbles: true, cancelable: true, submitter: s || null }) : new Event('submit', { bubbles: true, cancelable: true })); };
  if (typeof HTMLFormElement !== 'undefined' && HTMLFormElement.prototype) { freeze(HTMLFormElement.prototype, 'submit', () => {}); freeze(HTMLFormElement.prototype, 'requestSubmit', function(s) { fireJsSubmit(this, s || null); }); }
  document.addEventListener('click', (e) => { const b = !e.defaultPrevented && e.target && e.target.closest ? e.target.closest('button,input[type="submit"],input[type="image"]') : null; const t = b ? (b.getAttribute('type') || '').toLowerCase() : ''; if (b && !b.disabled && b.form && (b.tagName !== 'BUTTON' || !t || t === 'submit')) { e.preventDefault(); fireJsSubmit(b.form, b); } }, false);
  document.addEventListener('keydown', (e) => { const el = e.target; if (!e.defaultPrevented && e.key === 'Enter' && el && el.tagName === 'INPUT' && el.form && !/^(button|checkbox|radio|reset|file|submit|image)$/i.test(el.type || '')) { e.preventDefault(); fireJsSubmit(el.form, null); } }, false);
  window.addEventListener('submit', (e) => { e.preventDefault(); }, false);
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
})();"#;

/// Returns `true` only when a CDP-intercepted request in artifact sandbox mode is a `GET`
/// for the exact pre-authorized ephemeral preview URL.
pub fn is_sandbox_request_allowed(
    config: &ArtifactSandboxConfig,
    request_url: &str,
    method: &str,
) -> bool {
    method.eq_ignore_ascii_case("GET") && request_url == config.allowed_url
}

/// Returns the ordered CDP setup commands that lock down a Chromium page target for
/// sandboxed HTML artifact preview (JS guard, per-session token header, `Fetch.enable`,
/// and file-chooser interception).
pub fn sandbox_init_commands(
    config: &ArtifactSandboxConfig,
    token_header: &str,
) -> [(&'static str, Value); 5] {
    [
        (
            "Page.addScriptToEvaluateOnNewDocument",
            json!({ "source": ARTIFACT_SANDBOX_GUARD_JS, "runImmediately": true }),
        ),
        ("Network.enable", json!({})),
        (
            "Network.setExtraHTTPHeaders",
            json!({ "headers": { token_header: config.auth_token } }),
        ),
        (
            "Fetch.enable",
            json!({ "patterns": [{ "urlPattern": "*" }] }),
        ),
        (
            "Page.setInterceptFileChooserDialog",
            json!({ "enabled": true }),
        ),
    ]
}

/// Evaluates a CDP `Fetch.requestPaused` event under `ArtifactSandboxConfig`, returning the
/// exact `(cdp_method, params)` command to continue the authorized document load or fail any
/// outbound request, form submission, redirect, or subresource fetch.
pub fn sandbox_fetch_command(
    config: &ArtifactSandboxConfig,
    cdp_msg: &Value,
) -> Option<(&'static str, Value)> {
    if cdp_msg["method"].as_str() != Some("Fetch.requestPaused") {
        return None;
    }
    let request_id = cdp_msg
        .pointer("/params/requestId")
        .and_then(Value::as_str)?;
    let url = cdp_msg
        .pointer("/params/request/url")
        .and_then(Value::as_str)
        .unwrap_or("");
    let method = cdp_msg
        .pointer("/params/request/method")
        .and_then(Value::as_str)
        .unwrap_or("");
    if is_sandbox_request_allowed(config, url, method) {
        Some(("Fetch.continueRequest", json!({ "requestId": request_id })))
    } else {
        // W56: reply 204 No Content to blocked top-level Document navigations so Chromium cancels
        // the navigation without replacing the active sandboxed artifact with an error page.
        if cdp_msg
            .pointer("/params/resourceType")
            .and_then(Value::as_str)
            == Some("Document")
        {
            return Some((
                "Fetch.fulfillRequest",
                json!({ "requestId": request_id, "responseCode": 204, "responseHeaders": [] }),
            ));
        }
        Some((
            "Fetch.failRequest",
            json!({ "requestId": request_id, "errorReason": "BlockedByClient" }),
        ))
    }
}
