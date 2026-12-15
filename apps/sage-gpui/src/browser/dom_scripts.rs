//! Bounded DOM JavaScript builders and untrusted-element parser for CDP Find & Annotate.

use std::fmt::Write as _;

use serde_json::Value;

use super::cdp_ws::wipe_string;
use super::chromium::InspectedElement;

const MAX_TAG_CHARS: usize = 64;
const MAX_ID_CHARS: usize = 128;
const MAX_LABEL_CHARS: usize = 120;
const MAX_TEXT_CHARS: usize = 200;
const MAX_SELECTOR_CHARS: usize = 256;
const MAX_CLASSES_CHARS: usize = 256;
const MAX_URL_CHARS: usize = 2048;

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct AutofillOutcome {
    pub origin_mismatch: bool,
    pub filled_password: bool,
    pub filled_username: bool,
}

pub(super) fn encode_json_string_prealloc(raw: &str) -> Result<String, ()> {
    let mut buf = Vec::with_capacity(raw.len().saturating_mul(6).saturating_add(2));
    serde_json::to_writer(&mut buf, raw).map_err(|_| ())?;
    String::from_utf8(buf).map_err(|_| ())
}

pub(super) fn build_autofill_script(
    expected_origin: &str,
    username: &str,
    password: &str,
) -> Result<String, String> {
    let origin_js = serde_json::to_string(expected_origin)
        .map_err(|_| "Failed to encode autofill origin.".to_owned())?;
    let user_js = serde_json::to_string(username)
        .map_err(|_| "Failed to encode autofill username.".to_owned())?;
    let mut pass_js = encode_json_string_prealloc(password)
        .map_err(|()| "Failed to encode autofill credential.".to_owned())?;
    let mut out = String::with_capacity(origin_js.len() + user_js.len() + pass_js.len() + 2048);
    let _ = write!(
        out,
        "(() => {{ \
         if (window.location.origin !== ({origin_js})) \
           return {{ origin_mismatch: true, filled_password: false, filled_username: false }}; \
         const user = ({user_js}); const pass = ({pass_js}); \
         const vis = (el) => {{ if (!el || el.disabled || el.readOnly) return false; \
           const st = getComputedStyle(el); const r = el.getBoundingClientRect(); \
           return st.display !== 'none' && st.visibility !== 'hidden' && (r.width > 0 || r.height > 0); }}; \
         const pw = Array.from(document.querySelectorAll('input[type=\"password\"]')).find(vis); \
         if (!pw) return {{ origin_mismatch: false, filled_password: false, filled_username: false }}; \
         const scope = pw.form || document; \
         const inputs = Array.from(scope.querySelectorAll('input')); \
         const pwIdx = inputs.indexOf(pw); \
         let userEl = null; \
         for (let i = pwIdx - 1; i >= 0; i--) {{ \
           const cand = inputs[i]; \
           const t = (cand.type || 'text').toLowerCase(); \
           if ((t === 'email' || t === 'text' || t === 'tel') && vis(cand)) {{ userEl = cand; break; }} \
         }} \
         const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set; \
         const setVal = (el, v) => {{ \
           if (setter) setter.call(el, v); else el.value = v; \
           el.dispatchEvent(new Event('input', {{ bubbles: true }})); \
           el.dispatchEvent(new Event('change', {{ bubbles: true }})); \
         }}; \
         let filled_username = false; \
         if (userEl && user.length > 0) {{ setVal(userEl, user); filled_username = true; }} \
         setVal(pw, pass); \
         return {{ origin_mismatch: false, filled_password: true, filled_username }}; }})()"
    );
    wipe_string(&mut pass_js);
    Ok(out)
}

pub(super) fn parse_autofill_outcome(val: &Value) -> AutofillOutcome {
    AutofillOutcome {
        origin_mismatch: val
            .get("origin_mismatch")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        filled_password: val
            .get("filled_password")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        filled_username: val
            .get("filled_username")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }
}

pub(super) fn build_find_script(query: &str) -> Result<Option<String>, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let encoded = serde_json::to_string(trimmed)
        .map_err(|e| format!("Failed to encode search query: {e}"))?;
    Ok(Some(format!(
        "(() => {{ const q = ({encoded}).toLowerCase(); \
         const t = (document.body ? (document.body.innerText || '') : '')\
           .slice(0, 500000).toLowerCase(); \
         let c = 0, p = 0; \
         while ((p = t.indexOf(q, p)) !== -1) {{ c++; p += q.length; if (c >= 9999) break; }} \
         return c; }})()"
    )))
}

pub(super) fn build_inspect_script(x: f64, y: f64) -> Result<String, String> {
    if !x.is_finite() || !y.is_finite() {
        return Err("Invalid inspect coordinates".to_owned());
    }
    Ok(format!(
        "(() => {{ const el = document.elementFromPoint({x:.2}, {y:.2}); \
         if (!el) return null; \
         const r = el.getBoundingClientRect(); const tag = (el.tagName || '').toLowerCase(); \
         const id = el.id || ''; const classes = Array.from(el.classList || []).slice(0, 8); \
         const label = el.getAttribute('aria-label') || el.getAttribute('alt') \
           || el.getAttribute('title') || el.getAttribute('placeholder') || ''; \
         const text = (el.innerText || el.textContent || '')\
           .replace(/\\s+/g, ' ').trim().slice(0, 200); \
         const sel = tag + (id ? '#' + id : '') \
           + classes.slice(0, 2).map(c => '.' + c).join(''); \
         return {{ tag, id, classes, accessible_label: label.slice(0, 120), \
           text_snippet: text, selector: sel || tag || 'element', \
           rect: [r.x, r.y, r.width, r.height], url: location.href }}; }})()"
    ))
}

fn cap_chars(raw: &str, max_chars: usize) -> String {
    raw.chars().take(max_chars).collect()
}

pub(super) fn parse_inspected_element(val: &Value) -> Result<InspectedElement, String> {
    if val.is_null() {
        return Err("No DOM element found at that location.".to_owned());
    }
    let mut classes = Vec::new();
    let mut used = 0usize;
    if let Some(arr) = val.get("classes").and_then(Value::as_array) {
        for raw in arr.iter().take(16).filter_map(Value::as_str) {
            let sep = if classes.is_empty() { 0 } else { 2 };
            let budget = MAX_CLASSES_CHARS.saturating_sub(used + sep);
            if budget == 0 {
                break;
            }
            let piece = cap_chars(raw, budget);
            if !piece.is_empty() {
                used += sep + piece.chars().count();
                classes.push(piece);
            }
        }
    }
    let rect_arr = val.get("rect").and_then(Value::as_array);
    let rect = [0, 1, 2, 3].map(|i| {
        rect_arr
            .and_then(|a| a.get(i))
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
    });
    let capped = |key: &str, fb: &str, max: usize| {
        let raw = val.get(key).and_then(Value::as_str).unwrap_or(fb);
        cap_chars(raw, max)
    };
    let selector = capped("selector", "element", MAX_SELECTOR_CHARS);
    Ok(InspectedElement {
        selector: if selector.is_empty() {
            "element".to_owned()
        } else {
            selector
        },
        tag: capped("tag", "", MAX_TAG_CHARS),
        id: capped("id", "", MAX_ID_CHARS),
        classes,
        accessible_label: capped("accessible_label", "", MAX_LABEL_CHARS),
        text_snippet: capped("text_snippet", "", MAX_TEXT_CHARS),
        rect,
        url: capped("url", "", MAX_URL_CHARS),
    })
}

const AUDIBLE_CHECK_JS: &str = "(() => { \
  const els = document.querySelectorAll('audio,video'); \
  for (const el of els) { \
    if (!el.paused && !el.ended && !el.muted && el.volume > 0) return true; \
  } \
  return false; \
})()";

impl super::chromium::ChromiumSession {
    pub(super) fn step_history(
        &mut self,
        delta: isize,
    ) -> Result<super::chromium::FrameSnapshot, super::chromium::CdpError> {
        use super::chromium::CdpError;
        if self.sandbox.is_some() {
            return Err(CdpError::Command(
                "History disabled in sandboxed preview.".into(),
            ));
        }
        let hist = self.send_cdp("Page.getNavigationHistory", serde_json::json!({}))?;
        let idx = hist["currentIndex"].as_i64().unwrap_or(0) as isize;
        let entries = hist["entries"]
            .as_array()
            .ok_or_else(|| CdpError::Command("Missing history".into()))?;
        let target = idx + delta;
        if target < 0 || target as usize >= entries.len() {
            return self.capture_frame();
        }
        let id = entries[target as usize]["id"]
            .as_i64()
            .ok_or_else(|| CdpError::Command("Missing id".into()))?;
        self.send_cdp(
            "Page.navigateToHistoryEntry",
            serde_json::json!({ "entryId": id }),
        )?;
        self.wait_for_ready();
        self.capture_frame()
    }

    pub(super) fn drain_new_tab_urls(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_new_tab_urls)
    }

    pub(super) fn set_frozen(&mut self, frozen: bool) -> Result<(), super::chromium::CdpError> {
        if frozen {
            let _ = self.stop_screencast();
            let _ = self.send_cdp(
                "Page.setWebLifecycleState",
                serde_json::json!({ "state": "frozen" }),
            );
        } else {
            let _ = self.send_cdp(
                "Page.setWebLifecycleState",
                serde_json::json!({ "state": "active" }),
            );
        }
        Ok(())
    }

    pub(super) fn set_muted(&mut self, muted: bool) -> Result<(), super::chromium::CdpError> {
        self.muted = muted;
        if self.sandbox.is_some() {
            return Ok(());
        }
        let flag = if muted { "true" } else { "false" };
        let script = format!(
            "(() => {{ \
              window.__sageMuted = {flag}; \
              for (const el of document.querySelectorAll('audio,video')) {{ el.muted = {flag}; }} \
              if (!window.__sageMuteHooked) {{ \
                window.__sageMuteHooked = true; \
                document.addEventListener('play', (e) => {{ \
                  if (window.__sageMuted && e.target && 'muted' in e.target) e.target.muted = true; \
                }}, true); \
              }} \
            }})()"
        );
        let _ = self.eval_value(&script);
        Ok(())
    }

    pub(super) fn poll_media_audible(&mut self) -> Result<bool, super::chromium::CdpError> {
        if self.sandbox.is_some() || self.muted {
            return Ok(false);
        }
        Ok(self
            .eval_value(AUDIBLE_CHECK_JS)?
            .as_bool()
            .unwrap_or(false))
    }

    pub(super) fn link_url_at(
        &mut self,
        x: f64,
        y: f64,
    ) -> Result<Option<String>, super::chromium::CdpError> {
        if self.sandbox.is_some() || !x.is_finite() || !y.is_finite() {
            return Ok(None);
        }
        let expr = format!(
            "(function(x,y){{var e=document.elementFromPoint(x,y);var a=e&&e.closest?e.closest('a[href]'):null;return a&&a.href?String(a.href):'';}})({x:.1},{y:.1})"
        );
        let raw = self.eval_value(&expr)?;
        Ok(raw
            .as_str()
            .and_then(|s| super::fetch::validate_and_normalize_url(s).ok())
            .map(|u| u.to_string()))
    }
}
