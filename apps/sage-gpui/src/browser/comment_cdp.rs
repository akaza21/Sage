//! CDP element hover geometry, cached isolated-world DOM pick, scroll-tracked rects, and
//! Rust-masked PNG capture (`MM1`, `P2-4`, `P2-5`, `P3-4`).

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use gpui::SvgRenderer;
use sage_browser::{
    ElementRect, ElementViewport, PageElement, PickedElement, admit_screenshot, pick_element,
};
use serde_json::{Value, json};

use super::chromium::{CdpError, ChromiumSession};
use super::comment_mask::{
    CAPTURE_SAFE_NOTICE, find_sensitive_backend_ids, mask_png_boxes_in_rust, parse_page_element,
    quad_to_rect, readable_element_label, rect_visible_in_viewport,
};

#[derive(Debug, Clone)]
pub(super) struct CommentPickResult {
    pub picked: PickedElement,
    pub readable_label: String,
    pub screenshot_png: Option<Vec<u8>>,
    pub capture_notice: Option<String>,
    pub css_rect: (f64, f64, f64, f64),
    pub doc_rect: (f64, f64, f64, f64),
    pub backend_node_id: Option<i64>,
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
        svg: &SvgRenderer,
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
            "(() => {{ const el = document.elementFromPoint({x:.2}, {y:.2}); if (!el) return null; \
              const r = el.getBoundingClientRect(), tag = (el.tagName || '').toLowerCase(); \
              const ty = (el.getAttribute('type') || '').toLowerCase(), ac = (el.getAttribute('autocomplete') || '').toLowerCase(); \
              const controls = tag === 'input' || tag === 'textarea' || tag === 'select' || el.isContentEditable; \
              const sensitive = ty === 'password' || ty === 'hidden' || ac.includes('password') || ac.includes('cc-') || ac.includes('one-time'); \
              const cls = Array.from(el.classList || []).slice(0, 2).map(c => '.' + c).join(''); \
              const sel = (tag || 'div') + (el.id ? '#' + el.id : '') + cls; \
              const role = (el.getAttribute('role') || tag || 'generic').replace(/[^A-Za-z0-9-]/g, '') || 'generic'; \
              const name = (sensitive || controls) ? '' : (el.getAttribute('aria-label') || el.getAttribute('alt') || el.getAttribute('title') || ''); \
              const text = (sensitive || controls) ? '' : (el.innerText || el.textContent || '').replace(/\\s+/g, ' ').trim().slice(0, 400); \
              return {{ selector: sel, positional: tag || 'element', text, sensitive, controls, \
                title: document.title || '', role, name, url: location.href, \
                rect: {{ x: Math.max(0, r.x), y: Math.max(0, r.y), width: Math.max(1, r.width), height: Math.max(1, r.height) }}, \
                viewport: {{ x: window.scrollX || 0, y: window.scrollY || 0, width: window.innerWidth || 1, height: window.innerHeight || 1, \
                  clientWidth: document.documentElement.clientWidth || 1, clientHeight: document.documentElement.clientHeight || 1, scale: window.devicePixelRatio || 1 }} }}; }})()"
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
        let backend_node_id = self
            .send_cdp(
                "DOM.getNodeForLocation",
                json!({ "x": x.round() as i64, "y": y.round() as i64, "includeUserAgentShadowDOM": false }),
            )
            .ok()
            .and_then(|v| v["backendNodeId"].as_i64());
        let (sx, sy) = self
            .layout_metrics()
            .map(|(px, py, _, _)| (px, py))
            .unwrap_or((page.viewport.x, page.viewport.y));
        let (screenshot_png, capture_notice) = self.capture_pick_png(page.rect, svg);
        Ok(CommentPickResult {
            picked,
            readable_label,
            screenshot_png,
            capture_notice,
            css_rect: (page.rect.x, page.rect.y, page.rect.width, page.rect.height),
            doc_rect: (
                page.rect.x + sx,
                page.rect.y + sy,
                page.rect.width,
                page.rect.height,
            ),
            backend_node_id,
        })
    }

    pub(super) fn pick_comment_area(
        &mut self,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        tab_id: &str,
        svg: &SvgRenderer,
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
        let (sx, sy) = self
            .layout_metrics()
            .map(|(px, py, _, _)| (px, py))
            .unwrap_or((0.0, 0.0));
        let (vw, vh) = (
            f64::from(self.viewport_width.max(1)),
            f64::from(self.viewport_height.max(1)),
        );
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
                x: sx,
                y: sy,
                width: vw,
                height: vh,
                client_width: vw,
                client_height: vh,
                scale: self.display_scale.max(1.0),
            },
        };
        let url = self.last_url.clone();
        let picked = pick_element(&page, "region", "selected area", tab_id, &url)
            .map_err(|e| CdpError::Command(e.to_string()))?;
        let readable_label = readable_element_label(&page, "region", "selected area", true);
        let (screenshot_png, capture_notice) = self.capture_pick_png(rect, svg);
        Ok(CommentPickResult {
            picked,
            readable_label,
            screenshot_png,
            capture_notice,
            css_rect: (rect.x, rect.y, rect.width, rect.height),
            doc_rect: (rect.x + sx, rect.y + sy, rect.width, rect.height),
            backend_node_id: None,
        })
    }

    fn capture_pick_png(
        &mut self,
        vp_rect: ElementRect,
        svg: &SvgRenderer,
    ) -> (Option<Vec<u8>>, Option<String>) {
        match self.capture_masked_png(vp_rect, svg) {
            Ok(png) => (Some(png), None),
            Err(notice) => (None, Some(notice.to_owned())),
        }
    }

    pub(super) fn eval_isolated_or_main(&mut self, expression: &str) -> Result<Value, CdpError> {
        match self.eval_in_isolated_world(expression, false) {
            Ok(val) => Ok(val),
            Err(e) if e.is_transport() => Err(e),
            Err(_) => self.eval_value(expression),
        }
    }

    pub(super) fn refresh_annotation_rects(
        &mut self,
        items: &[super::warm_start::AnnotationRectQuery],
    ) -> Result<Vec<super::warm_start::AnnotationRectResult>, CdpError> {
        if self.sandbox.is_some() || items.is_empty() {
            return Ok(Vec::new());
        }
        let (page_x, page_y, vp_w, vp_h) = self.layout_metrics()?;
        let mut out = Vec::with_capacity(items.len());
        for &(ord, bnid, doc_rect) in items {
            let rect = match bnid {
                Some(id) => self
                    .box_model_viewport_rect(id)?
                    .filter(|r| rect_visible_in_viewport(*r, vp_w, vp_h)),
                None => {
                    let r = (
                        doc_rect.0 - page_x,
                        doc_rect.1 - page_y,
                        doc_rect.2,
                        doc_rect.3,
                    );
                    rect_visible_in_viewport(r, vp_w, vp_h).then_some(r)
                }
            };
            out.push((ord, rect));
        }
        Ok(out)
    }

    fn layout_metrics(&mut self) -> Result<(f64, f64, f64, f64), CdpError> {
        let m = self.send_cdp("Page.getLayoutMetrics", json!({}))?;
        let vp = if m["cssLayoutViewport"].is_object() {
            &m["cssLayoutViewport"]
        } else {
            &m["layoutViewport"]
        };
        Ok((
            vp["pageX"].as_f64().unwrap_or(0.0).max(0.0),
            vp["pageY"].as_f64().unwrap_or(0.0).max(0.0),
            vp["clientWidth"]
                .as_f64()
                .unwrap_or_else(|| f64::from(self.viewport_width.max(1))),
            vp["clientHeight"]
                .as_f64()
                .unwrap_or_else(|| f64::from(self.viewport_height.max(1))),
        ))
    }

    fn box_model_viewport_rect(
        &mut self,
        backend_node_id: i64,
    ) -> Result<Option<(f64, f64, f64, f64)>, CdpError> {
        match self.send_cdp(
            "DOM.getBoxModel",
            json!({ "backendNodeId": backend_node_id }),
        ) {
            Ok(v) => Ok(v
                .pointer("/model/border")
                .and_then(Value::as_array)
                .and_then(|q| quad_to_rect(q))),
            Err(CdpError::Command(msg))
                if msg.contains("box model")
                    || msg.contains("not an Element")
                    || msg.contains("No node") =>
            {
                Ok(None)
            }
            Err(err) => Err(err),
        }
    }

    /// Captures `vp_rect` in document coordinates (`P2-5`), pierces open and closed shadow roots
    /// via `DOM.getFlattenedDocument`, and paints opaque boxes over sensitive regions in Rust (`P2-4`).
    fn capture_masked_png(
        &mut self,
        vp_rect: ElementRect,
        svg: &SvgRenderer,
    ) -> Result<Vec<u8>, &'static str> {
        let (page_x, page_y, _, _) = self.layout_metrics().map_err(|_| CAPTURE_SAFE_NOTICE)?;
        let doc = self
            .send_cdp(
                "DOM.getFlattenedDocument",
                json!({ "depth": -1, "pierce": true }),
            )
            .map_err(|_| CAPTURE_SAFE_NOTICE)?;
        let nodes = doc["nodes"].as_array().ok_or(CAPTURE_SAFE_NOTICE)?;
        let clip_x = (vp_rect.x + page_x).max(0.0);
        let clip_y = (vp_rect.y + page_y).max(0.0);
        let clip_w = vp_rect.width.round().clamp(1.0, 1920.0) as u32;
        let clip_h = vp_rect.height.round().clamp(1.0, 1080.0) as u32;
        let mut mask_rects = Vec::new();
        for bnid in find_sensitive_backend_ids(nodes) {
            let Some((bx, by, bw, bh)) = self
                .box_model_viewport_rect(bnid)
                .map_err(|_| CAPTURE_SAFE_NOTICE)?
            else {
                continue;
            };
            if bx < vp_rect.x + f64::from(clip_w)
                && bx + bw > vp_rect.x
                && by < vp_rect.y + f64::from(clip_h)
                && by + bh > vp_rect.y
            {
                mask_rects.push((bx - vp_rect.x, by - vp_rect.y, bw, bh));
            }
        }
        let shot = self
            .send_cdp(
                "Page.captureScreenshot",
                json!({
                    "format": "png",
                    "clip": {
                        "x": clip_x,
                        "y": clip_y,
                        "width": f64::from(clip_w),
                        "height": f64::from(clip_h),
                        "scale": 1,
                    },
                }),
            )
            .map_err(|_| CAPTURE_SAFE_NOTICE)?;
        let raw_png = STANDARD
            .decode(shot["data"].as_str().ok_or(CAPTURE_SAFE_NOTICE)?)
            .map_err(|_| CAPTURE_SAFE_NOTICE)?;
        let (out_w, out_h, final_png) = if mask_rects.is_empty() {
            (clip_w, clip_h, raw_png)
        } else {
            mask_png_boxes_in_rust(
                &raw_png,
                &mask_rects,
                (f64::from(clip_w), f64::from(clip_h)),
                svg,
            )
            .map_err(|_| CAPTURE_SAFE_NOTICE)?
        };
        admit_screenshot(out_w, out_h, final_png.len()).map_err(|_| CAPTURE_SAFE_NOTICE)?;
        Ok(final_png)
    }
}
