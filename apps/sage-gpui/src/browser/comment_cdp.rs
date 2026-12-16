//! CDP element hover geometry, isolated-world DOM pick, and redacted PNG capture (`N2`, `N3`, `N8`).

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use sage_browser::{
    ElementRect, ElementViewport, PageElement, PickedElement, admit_screenshot, pick_element,
};
use serde_json::{Value, json};

use super::chromium::{CdpError, ChromiumSession};

#[derive(Debug, Clone)]
pub(super) struct CommentPickResult {
    pub picked: PickedElement,
    pub readable_label: String,
    pub screenshot_png: Option<Vec<u8>>,
    pub css_rect: (f64, f64, f64, f64),
}

#[derive(Debug, Clone, Copy)]
pub(super) struct CommentDrag {
    pub start_css: (f64, f64),
    pub cur_css: (f64, f64),
    pub start_local: (f32, f32),
    pub cur_local: (f32, f32),
}

impl CommentDrag {
    pub(super) fn css_rect(self) -> (f64, f64, f64, f64) {
        let x = self.start_css.0.min(self.cur_css.0);
        let y = self.start_css.1.min(self.cur_css.1);
        let w = (self.cur_css.0 - self.start_css.0).abs();
        let h = (self.cur_css.1 - self.start_css.1).abs();
        (x, y, w, h)
    }

    pub(super) fn local_rect(self) -> (f32, f32, f32, f32) {
        let x = self.start_local.0.min(self.cur_local.0);
        let y = self.start_local.1.min(self.cur_local.1);
        let w = (self.cur_local.0 - self.start_local.0).abs();
        let h = (self.cur_local.1 - self.start_local.1).abs();
        (x, y, w, h)
    }
}

/// Converts a picked element into a concise, human-readable label (never a raw HTML tag like `pre`).
pub(super) fn readable_element_label(
    page: &PageElement,
    role: &str,
    name: &str,
    is_area: bool,
) -> String {
    if is_area {
        return format!(
            "Area screenshot ({}×{})",
            page.rect.width.round() as i64,
            page.rect.height.round() as i64
        );
    }
    if page.sensitive || page.controls {
        return "Form field (redacted)".to_owned();
    }
    let clean_text = page.text.split_whitespace().collect::<Vec<_>>().join(" ");
    if !clean_text.is_empty() {
        return truncate_label(&clean_text, 48);
    }
    let clean_name = name.trim();
    if !clean_name.is_empty() {
        return truncate_label(clean_name, 48);
    }
    human_role_label(role).to_owned()
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn human_role_label(role: &str) -> &'static str {
    match role.to_ascii_lowercase().as_str() {
        "a" | "link" => "Link",
        "button" => "Button",
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "heading" => "Heading",
        "img" | "image" | "svg" | "figure" | "canvas" => "Image",
        "pre" | "code" => "Code block",
        "p" | "paragraph" => "Paragraph",
        "li" | "listitem" => "List item",
        "ul" | "ol" | "list" => "List",
        "table" | "grid" | "tr" | "td" | "th" => "Table",
        "nav" | "navigation" => "Navigation",
        "header" | "banner" => "Header",
        "footer" | "contentinfo" => "Footer",
        "article" => "Article",
        "main" => "Main content",
        "section" | "region" => "Section",
        _ => "Page element",
    }
}

impl ChromiumSession {
    pub(super) fn hover_comment_node(
        &mut self,
        x: f64,
        y: f64,
    ) -> Result<Option<(f64, f64, f64, f64)>, CdpError> {
        if self.sandbox.is_some() || !x.is_finite() || !y.is_finite() {
            return Ok(None);
        }
        let script = format!(
            "(() => {{ \
              const el = document.elementFromPoint({x:.2}, {y:.2}); \
              if (!el) return null; \
              const r = el.getBoundingClientRect(); \
              if (r.width < 1 || r.height < 1) return null; \
              return {{ x: r.x, y: r.y, w: r.width, h: r.height }}; \
            }})()"
        );
        let Ok(val) = self.eval_isolated_or_main(&script) else {
            return Ok(None);
        };
        if val.is_null() {
            return Ok(None);
        }
        let (rx, ry, rw, rh) = (
            val["x"].as_f64().unwrap_or(0.0),
            val["y"].as_f64().unwrap_or(0.0),
            val["w"].as_f64().unwrap_or(0.0),
            val["h"].as_f64().unwrap_or(0.0),
        );
        Ok((rw >= 1.0 && rh >= 1.0).then_some((rx, ry, rw, rh)))
    }

    pub(super) fn pick_comment_element(
        &mut self,
        x: f64,
        y: f64,
        tab_id: &str,
    ) -> Result<CommentPickResult, CdpError> {
        if self.sandbox.is_some() {
            return Err(CdpError::Command(
                "Annotation mode is disabled in sandboxed preview.".into(),
            ));
        }
        if !x.is_finite() || !y.is_finite() {
            return Err(CdpError::Command("Invalid annotation coordinates.".into()));
        }
        let script = format!(
            "(() => {{ \
              const el = document.elementFromPoint({x:.2}, {y:.2}); \
              if (!el) return null; \
              const r = el.getBoundingClientRect(); \
              const tag = (el.tagName || '').toLowerCase(); \
              const type = (el.getAttribute('type') || '').toLowerCase(); \
              const ac = (el.getAttribute('autocomplete') || '').toLowerCase(); \
              const controls = tag === 'input' || tag === 'textarea' || tag === 'select' || el.isContentEditable \
                || !!el.shadowRoot || !!(el.querySelector && el.querySelector('input,textarea,select,[contenteditable],iframe')); \
              const sensitive = type === 'password' || type === 'hidden' \
                || ac.includes('password') || ac.includes('cc-') || ac.includes('one-time'); \
              const id = el.id || ''; \
              const cls = Array.from(el.classList || []).slice(0, 2).map(c => '.' + c).join(''); \
              const sel = (tag || 'div') + (id ? '#' + id : '') + cls; \
              const role = (el.getAttribute('role') || tag || 'generic').replace(/[^A-Za-z0-9-]/g, '') || 'generic'; \
              const name = (sensitive || controls) ? '' : (el.getAttribute('aria-label') || el.getAttribute('alt') || el.getAttribute('title') || ''); \
              const text = (sensitive || controls) ? '' : (el.innerText || el.textContent || '').replace(/\\s+/g, ' ').trim().slice(0, 400); \
              return {{ \
                selector: sel, positional: tag || 'element', text, sensitive, controls, \
                title: document.title || '', role, name, url: location.href, \
                rect: {{ x: Math.max(0, r.x), y: Math.max(0, r.y), width: Math.max(1, r.width), height: Math.max(1, r.height) }}, \
                viewport: {{ x: window.scrollX || 0, y: window.scrollY || 0, width: window.innerWidth || 1, height: window.innerHeight || 1, clientWidth: document.documentElement.clientWidth || 1, clientHeight: document.documentElement.clientHeight || 1, scale: window.devicePixelRatio || 1 }} \
              }}; \
            }})()"
        );
        let val = self.eval_isolated_or_main(&script)?;
        if val.is_null() {
            return Err(CdpError::Command(
                "No element found at that location.".into(),
            ));
        }
        let mut page = parse_page_element(&val);
        if !page.text.is_empty() {
            page.text = sage_browser::redact_console(&page.text);
        }
        let role = val["role"].as_str().unwrap_or("generic");
        let name = sage_browser::redact_console(val["name"].as_str().unwrap_or(""));
        let url = val["url"].as_str().unwrap_or(&self.last_url).to_owned();
        let picked = pick_element(&page, role, &name, tab_id, &url)
            .map_err(|e| CdpError::Command(e.to_string()))?;
        let readable_label = readable_element_label(&page, role, &name, false);
        // P2-1 / N8: never attach PNG pixels if the region overlaps any form control, sensitive
        // input, shadow-DOM input, canvas, or iframe.
        let clip =
            if page.sensitive || page.controls || self.region_has_sensitive_or_iframe(page.rect) {
                None
            } else {
                self.capture_clipped_png(page.rect)
            };
        Ok(CommentPickResult {
            picked,
            readable_label,
            screenshot_png: clip,
            css_rect: (page.rect.x, page.rect.y, page.rect.width, page.rect.height),
        })
    }

    pub(super) fn pick_comment_area(
        &mut self,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        tab_id: &str,
    ) -> Result<CommentPickResult, CdpError> {
        if self.sandbox.is_some() {
            return Err(CdpError::Command(
                "Annotation mode is disabled in sandboxed preview.".into(),
            ));
        }
        let rect = ElementRect {
            x: x.max(0.0),
            y: y.max(0.0),
            width: w.max(1.0),
            height: h.max(1.0),
        };
        let page = PageElement {
            selector: format!(
                "area[{}x{}]",
                rect.width.round() as i64,
                rect.height.round() as i64
            ),
            positional: "area".to_owned(),
            text: String::new(),
            sensitive: false,
            controls: false,
            title: self.last_title.clone(),
            rect,
            viewport: ElementViewport {
                x: 0.0,
                y: 0.0,
                width: f64::from(self.viewport_width.max(1)),
                height: f64::from(self.viewport_height.max(1)),
                client_width: f64::from(self.viewport_width.max(1)),
                client_height: f64::from(self.viewport_height.max(1)),
                scale: self.display_scale.max(1.0),
            },
        };
        let url = self.last_url.clone();
        let picked = pick_element(&page, "region", "selected area", tab_id, &url)
            .map_err(|e| CdpError::Command(e.to_string()))?;
        let readable_label = readable_element_label(&page, "region", "selected area", true);
        let clip = if self.region_has_sensitive_or_iframe(rect) {
            None
        } else {
            self.capture_clipped_png(rect)
        };
        Ok(CommentPickResult {
            picked,
            readable_label,
            screenshot_png: clip,
            css_rect: (rect.x, rect.y, rect.width, rect.height),
        })
    }

    pub(super) fn eval_isolated_or_main(&mut self, expression: &str) -> Result<Value, CdpError> {
        if let Ok(tree) = self.send_cdp("Page.getFrameTree", json!({}))
            && let Some(fid) = tree
                .pointer("/frameTree/frame/id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            && let Ok(world) = self.send_cdp(
                "Page.createIsolatedWorld",
                json!({ "frameId": fid, "worldName": "sage_comment_pick" }),
            )
            && let Some(cid) = world["executionContextId"].as_i64()
        {
            let res = self.send_cdp(
                "Runtime.evaluate",
                json!({ "contextId": cid, "expression": expression, "returnByValue": true }),
            )?;
            return Ok(res["result"]["value"].clone());
        }
        self.eval_value(expression)
    }

    /// Fail-closed check (`P2-1`): returns `true` when any form control, contenteditable, canvas,
    /// iframe, or open shadow-DOM descendant intersects `rect` (or when inspection fails).
    fn region_has_sensitive_or_iframe(&mut self, rect: ElementRect) -> bool {
        let (x, y, r, b) = (rect.x, rect.y, rect.x + rect.width, rect.y + rect.height);
        let expr = format!(
            "(() => {{ \
              const rx = {x:.2}, ry = {y:.2}, rr = {r:.2}, rb = {b:.2}; \
              const hits = (el) => {{ \
                const q = el.getBoundingClientRect ? el.getBoundingClientRect() : null; \
                return q && q.width > 0 && q.height > 0 && q.left < rr && q.right > rx && q.top < rb && q.bottom > ry; \
              }}; \
              const isSensitive = (el) => {{ \
                const tag = (el.tagName || '').toLowerCase(); \
                if (tag === 'iframe' || tag === 'frame' || tag === 'object' || tag === 'embed' \
                  || tag === 'input' || tag === 'textarea' || tag === 'select' || tag === 'canvas') return true; \
                if (el.isContentEditable) return true; \
                const ac = (el.getAttribute && el.getAttribute('autocomplete') || '').toLowerCase(); \
                return ac.includes('password') || ac.includes('cc-') || ac.includes('one-time'); \
              }}; \
              const walk = (root) => {{ \
                const nodes = root.querySelectorAll ? root.querySelectorAll('*') : []; \
                for (let i = 0; i < nodes.length; i++) {{ \
                  const n = nodes[i]; \
                  if (isSensitive(n) && hits(n)) return true; \
                  if (n.shadowRoot && walk(n.shadowRoot)) return true; \
                }} \
                return false; \
              }}; \
              return walk(document); \
            }})()"
        );
        self.eval_isolated_or_main(&expr)
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(true)
    }

    fn capture_clipped_png(&mut self, rect: ElementRect) -> Option<Vec<u8>> {
        let w = rect.width.round().clamp(1.0, 2048.0) as u32;
        let h = rect.height.round().clamp(1.0, 2048.0) as u32;
        let shot = self
            .send_cdp(
                "Page.captureScreenshot",
                json!({
                    "format": "png",
                    "clip": {
                        "x": rect.x.max(0.0),
                        "y": rect.y.max(0.0),
                        "width": f64::from(w),
                        "height": f64::from(h),
                        "scale": 1,
                    },
                }),
            )
            .ok()?;
        let bytes = STANDARD.decode(shot["data"].as_str()?).ok()?;
        admit_screenshot(w, h, bytes.len()).ok()?;
        Some(bytes)
    }
}

fn parse_page_element(val: &Value) -> PageElement {
    let rect_v = &val["rect"];
    let vp_v = &val["viewport"];
    PageElement {
        selector: val["selector"].as_str().unwrap_or("element").to_owned(),
        positional: val["positional"].as_str().unwrap_or("element").to_owned(),
        text: val["text"].as_str().unwrap_or("").to_owned(),
        sensitive: val["sensitive"].as_bool().unwrap_or(true),
        controls: val["controls"].as_bool().unwrap_or(false),
        title: val["title"].as_str().unwrap_or("").to_owned(),
        rect: ElementRect {
            x: rect_v["x"].as_f64().unwrap_or(0.0),
            y: rect_v["y"].as_f64().unwrap_or(0.0),
            width: rect_v["width"].as_f64().unwrap_or(1.0).max(1.0),
            height: rect_v["height"].as_f64().unwrap_or(1.0).max(1.0),
        },
        viewport: ElementViewport {
            x: vp_v["x"].as_f64().unwrap_or(0.0).max(0.0),
            y: vp_v["y"].as_f64().unwrap_or(0.0).max(0.0),
            width: vp_v["width"].as_f64().unwrap_or(1.0).max(1.0),
            height: vp_v["height"].as_f64().unwrap_or(1.0).max(1.0),
            client_width: vp_v["clientWidth"].as_f64().unwrap_or(1.0).max(1.0),
            client_height: vp_v["clientHeight"].as_f64().unwrap_or(1.0).max(1.0),
            scale: vp_v["scale"].as_f64().unwrap_or(1.0).clamp(0.5, 4.0),
        },
    }
}
