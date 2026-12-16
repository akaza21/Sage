//! Bounded DOM JavaScript builders for CDP autofill and link resolution.

use std::fmt::Write as _;

use serde_json::Value;

use super::cdp_wire::wipe_string;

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

impl super::chromium::ChromiumSession {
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
