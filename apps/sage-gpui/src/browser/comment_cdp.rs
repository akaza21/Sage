//! CDP highlight, isolated-world DOM pick, and clipped PNG capture for comment-on-page (`BP-9`).

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use sage_browser::{
    ElementRect, ElementViewport, HIDE_OUTLINE, PageElement, PickedElement, admit_screenshot,
    inspect_params, pick_element,
};
use serde_json::{Value, json};

use super::chromium::{CdpError, ChromiumSession};

#[derive(Debug, Clone)]
pub(super) struct CommentPickResult {
    pub picked: PickedElement,
    pub screenshot_png: Option<Vec<u8>>,
    pub anchor_local: (f32, f32),
    pub is_area: bool,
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

impl ChromiumSession {
    pub(super) fn set_comment_mode(&mut self, active: bool) -> Result<(), CdpError> {
        if self.sandbox.is_some() {
            return Ok(());
        }
        if active {
            let _ = self.send_cdp("DOM.enable", json!({}));
            let _ = self.send_cdp("Overlay.enable", json!({}));
            let _ = self.send_cdp("DOM.getDocument", json!({ "depth": 0, "pierce": true }));
            let params: Value =
                serde_json::from_str(&inspect_params()).unwrap_or_else(|_| json!({}));
            let _ = self.send_cdp("Overlay.setInspectMode", params);
        } else {
            let _ = self.send_cdp(
                "Overlay.setInspectMode",
                json!({ "mode": "none", "highlightConfig": {} }),
            );
            let _ = self.send_cdp("Overlay.hideHighlight", json!({}));
            let _ = self.send_cdp(HIDE_OUTLINE.0, json!({}));
            let _ = self.send_cdp("Overlay.disable", json!({}));
            let _ = self.send_cdp("DOM.disable", json!({}));
        }
        Ok(())
    }

    pub(super) fn hover_comment_node(&mut self, x: f64, y: f64) -> Result<(), CdpError> {
        if self.sandbox.is_some() || !x.is_finite() || !y.is_finite() {
            return Ok(());
        }
        let Ok(loc) = self.send_cdp(
            "DOM.getNodeForLocation",
            json!({
                "x": x.round() as i64,
                "y": y.round() as i64,
                "includeUserAgentShadowDOM": false,
            }),
        ) else {
            return Ok(());
        };
        let Some(backend_id) = loc.get("backendNodeId").and_then(Value::as_i64) else {
            return Ok(());
        };
        let cfg = serde_json::from_str::<Value>(&inspect_params())
            .ok()
            .and_then(|v| v.get("highlightConfig").cloned())
            .unwrap_or_else(|| json!({}));
        let _ = self.send_cdp(
            "Overlay.highlightNode",
            json!({ "highlightConfig": cfg, "backendNodeId": backend_id }),
        );
        Ok(())
    }

    pub(super) fn pick_comment_element(
        &mut self,
        x: f64,
        y: f64,
        anchor_local: (f32, f32),
        tab_id: &str,
    ) -> Result<CommentPickResult, CdpError> {
        if self.sandbox.is_some() {
            return Err(CdpError::Command(
                "Comment mode is disabled in sandboxed preview.".into(),
            ));
        }
        if !x.is_finite() || !y.is_finite() {
            return Err(CdpError::Command("Invalid comment coordinates.".into()));
        }
        let script = format!(
            "(() => {{ \
              const el = document.elementFromPoint({x:.2}, {y:.2}); \
              if (!el) return null; \
              const r = el.getBoundingClientRect(); \
              const tag = (el.tagName || '').toLowerCase(); \
              const type = (el.getAttribute('type') || '').toLowerCase(); \
              const ac = (el.getAttribute('autocomplete') || '').toLowerCase(); \
              const controls = tag === 'input' || tag === 'textarea' || tag === 'select' || el.isContentEditable; \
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
        let page = parse_page_element(&val);
        let role = val["role"].as_str().unwrap_or("generic");
        let name = val["name"].as_str().unwrap_or("");
        let url = val["url"].as_str().unwrap_or(&self.last_url).to_owned();
        let picked = pick_element(&page, role, name, tab_id, &url)
            .map_err(|e| CdpError::Command(e.to_string()))?;
        let clip = self.capture_clipped_png(page.rect);
        Ok(CommentPickResult {
            picked,
            screenshot_png: clip,
            anchor_local,
            is_area: false,
        })
    }

    pub(super) fn pick_comment_area(
        &mut self,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        anchor_local: (f32, f32),
        tab_id: &str,
    ) -> Result<CommentPickResult, CdpError> {
        if self.sandbox.is_some() {
            return Err(CdpError::Command(
                "Comment mode is disabled in sandboxed preview.".into(),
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
        let clip = self.capture_clipped_png(rect);
        Ok(CommentPickResult {
            picked,
            screenshot_png: clip,
            anchor_local,
            is_area: true,
        })
    }

    fn eval_isolated_or_main(&mut self, expression: &str) -> Result<Value, CdpError> {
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
