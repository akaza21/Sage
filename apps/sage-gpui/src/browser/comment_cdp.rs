//! CDP element hover geometry, cached isolated-world DOM pick, scroll-tracked rects, and
//! Rust-masked PNG capture (`MM1`, `P2-4`, `P2-5`, `P3-4`).

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use gpui::SvgRenderer;
use sage_browser::{
    ElementRect, ElementViewport, PageElement, PickedElement, collect_snapshot_mask_rects,
    pick_element,
};
use serde_json::{Value, json};

use super::chromium::{CdpError, ChromiumSession};
use super::comment_mask::{finalize_capture_png, parse_page_element, readable_element_label};

const MAX_SNAPSHOT_MASK_RECTS: usize = 256;

#[derive(Debug, Clone)]
pub(super) struct CommentPickResult {
    pub picked: PickedElement,
    pub readable_label: String,
    pub screenshot_png: Option<Vec<u8>>,
    pub screenshot_withheld: bool,
    pub doc_rect: (f64, f64, f64, f64),
}

#[derive(Debug, Clone, Copy)]
pub(super) struct LayoutMetrics {
    pub page_x: f64,
    pub page_y: f64,
    pub client_width: f64,
    pub client_height: f64,
    pub snapshot_scale: Option<f64>,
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
                rect: {{ x: r.x, y: r.y, width: Math.max(1, r.width), height: Math.max(1, r.height) }}, \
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
        let (sx, sy) = (page.viewport.x, page.viewport.y);
        self.audio.last_scroll = (sx, sy);
        let (screenshot_png, screenshot_withheld) = self.capture_pick_png(page.rect, svg);
        Ok(CommentPickResult {
            picked,
            readable_label,
            screenshot_png,
            screenshot_withheld,
            doc_rect: (
                page.rect.x + sx,
                page.rect.y + sy,
                page.rect.width,
                page.rect.height,
            ),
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
            .map(|m| (m.page_x, m.page_y))
            .unwrap_or(self.audio.last_scroll);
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
                scale: self.device_scale.max(1.0),
            },
        };
        let url = self.last_url.clone();
        let picked = pick_element(&page, "region", "selected area", tab_id, &url)
            .map_err(|e| CdpError::Command(e.to_string()))?;
        let readable_label = readable_element_label(&page, "region", "selected area", true);
        let (screenshot_png, screenshot_withheld) = self.capture_pick_png(rect, svg);
        Ok(CommentPickResult {
            picked,
            readable_label,
            screenshot_png,
            screenshot_withheld,
            doc_rect: (rect.x + sx, rect.y + sy, rect.width, rect.height),
        })
    }

    fn capture_pick_png(
        &mut self,
        vp_rect: ElementRect,
        svg: &SvgRenderer,
    ) -> (Option<Vec<u8>>, bool) {
        match self.capture_masked_png(vp_rect, svg) {
            Ok(png) => (Some(png), false),
            Err(reason) => {
                tracing::warn!(reason = %reason, "annotation screenshot capture withheld");
                (None, true)
            }
        }
    }

    pub(super) fn eval_isolated_or_main(&mut self, expression: &str) -> Result<Value, CdpError> {
        match self.eval_in_isolated_world(expression, false) {
            Ok(val) => Ok(val),
            Err(e) if e.is_transport() || matches!(e, CdpError::Timeout(_)) => Err(e),
            Err(_) => self.eval_value(expression),
        }
    }

    pub(super) fn layout_metrics(&mut self) -> Result<LayoutMetrics, CdpError> {
        self.layout_metrics_timeout(super::cdp_pipe::IO_TIMEOUT)
    }

    pub(super) fn layout_metrics_timeout(
        &mut self,
        timeout: std::time::Duration,
    ) -> Result<LayoutMetrics, CdpError> {
        let m = self.bus.send_command_timeout(
            Some(&self.session_id),
            "Page.getLayoutMetrics",
            json!({}),
            timeout,
        )?;
        let vp = if m["cssLayoutViewport"].is_object() {
            &m["cssLayoutViewport"]
        } else {
            &m["layoutViewport"]
        };
        // W50-P1-1 / W51-P3-2: derive DOMSnapshot coordinate scale from Chromium's own raw vs CSS
        // content size; fail closed (`None`) when missing rather than assuming 1.0.
        let snapshot_scale = m
            .pointer("/contentSize/width")
            .and_then(Value::as_f64)
            .zip(m.pointer("/cssContentSize/width").and_then(Value::as_f64))
            .filter(|(r, c)| r.is_finite() && c.is_finite() && *r > 0.0 && *c > 0.0)
            .map(|(r, c)| (r / c).clamp(0.25, 8.0));
        Ok(LayoutMetrics {
            page_x: vp["pageX"].as_f64().unwrap_or(0.0).max(0.0),
            page_y: vp["pageY"].as_f64().unwrap_or(0.0).max(0.0),
            client_width: vp["clientWidth"]
                .as_f64()
                .unwrap_or_else(|| f64::from(self.viewport_width.max(1))),
            client_height: vp["clientHeight"]
                .as_f64()
                .unwrap_or_else(|| f64::from(self.viewport_height.max(1))),
            snapshot_scale,
        })
    }

    /// Captures `vp_rect` via `Page.captureScreenshot { captureBeyondViewport: false }` + one
    /// `DOMSnapshot.captureSnapshot` (without enabling DOM tracking), retrying once if scroll
    /// offsets moved between the screenshot and snapshot (`Scope Cut 1`, `NN1`, `W49-P1-1`).
    fn capture_masked_png(
        &mut self,
        vp_rect: ElementRect,
        svg: &SvgRenderer,
    ) -> Result<Vec<u8>, String> {
        for attempt in 0..2 {
            let lm = self.layout_metrics().map_err(|e| e.into_message())?;
            let snapshot_scale = lm
                .snapshot_scale
                .ok_or_else(|| "layout metrics missing snapshot scale ratio".to_owned())?;
            let (page_x, page_y, vp_w, vp_h) =
                (lm.page_x, lm.page_y, lm.client_width, lm.client_height);
            let vx = vp_rect.x.clamp(0.0, (vp_w - 1.0).max(0.0));
            let vy = vp_rect.y.clamp(0.0, (vp_h - 1.0).max(0.0));
            let clip_w = (vp_rect.width + vp_rect.x.min(0.0))
                .max(1.0)
                .min((vp_w - vx).max(1.0))
                .round()
                .clamp(1.0, 1920.0) as u32;
            let clip_h = (vp_rect.height + vp_rect.y.min(0.0))
                .max(1.0)
                .min((vp_h - vy).max(1.0))
                .round()
                .clamp(1.0, 1080.0) as u32;
            let (clip_x, clip_y) = ((vx + page_x).max(0.0), (vy + page_y).max(0.0));
            let shot = self
                .send_cdp(
                    "Page.captureScreenshot",
                    json!({
                        "format": "png",
                        "captureBeyondViewport": false,
                        "clip": {
                            "x": clip_x,
                            "y": clip_y,
                            "width": f64::from(clip_w),
                            "height": f64::from(clip_h),
                            "scale": 1,
                        },
                    }),
                )
                .map_err(|e| e.into_message())?;
            // W55: discard any transient clip-sized screencast frame emitted during clipped shot.
            self.drain_and_process_events();
            self.audio.pending_screencast = None;
            let snap = self
                .send_cdp(
                    "DOMSnapshot.captureSnapshot",
                    json!({ "computedStyles": [] }),
                )
                .map_err(|e| e.into_message())?;
            let ((snap_sx, snap_sy), mask_rects) = collect_snapshot_mask_rects(
                &snap,
                (clip_x, clip_y, f64::from(clip_w), f64::from(clip_h)),
                snapshot_scale,
                MAX_SNAPSHOT_MASK_RECTS,
            )
            .map_err(str::to_owned)?;
            if (snap_sx - page_x).abs() > 0.5 || (snap_sy - page_y).abs() > 0.5 {
                if attempt == 0 {
                    continue;
                }
                return Err("scroll offset changed during capture".to_owned());
            }
            let raw_png = STANDARD
                .decode(
                    shot["data"]
                        .as_str()
                        .ok_or_else(|| "screenshot missing data".to_owned())?,
                )
                .map_err(|e| e.to_string())?;
            return finalize_capture_png(
                raw_png,
                &mask_rects,
                (f64::from(clip_w), f64::from(clip_h)),
                svg,
            );
        }
        Err("capture retry exhausted".to_owned())
    }
}
