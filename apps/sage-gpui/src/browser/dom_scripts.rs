//! Bounded DOM JavaScript builders and untrusted-element parser for CDP Find & Annotate.

use serde_json::Value;

use super::chromium::InspectedElement;

const MAX_TAG_CHARS: usize = 64;
const MAX_ID_CHARS: usize = 128;
const MAX_LABEL_CHARS: usize = 120;
const MAX_TEXT_CHARS: usize = 200;
const MAX_SELECTOR_CHARS: usize = 256;
const MAX_CLASSES_CHARS: usize = 256;
const MAX_URL_CHARS: usize = 2048;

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
