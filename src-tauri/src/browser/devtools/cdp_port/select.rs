use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::{
    acp::browser::BrowserFailure,
    browser::annotate::{element::PageElement, selection::Frame},
};

use super::{CdpPort, CdpTransport, inspect::HIDE_OUTLINE, world::left};

pub(super) const READ_TIMEOUT: Duration = Duration::from_secs(5);
pub(super) const ELEMENT_BYTES: usize = 65_536;
const FRAME_BYTES: usize = 8_000_000;

/// Steps use `:nth-child(k of tag)` because `tag:pseudo` would read as a URL
/// scheme to `redact_console` and fail the send-time check. It never reads a
/// form control's value, and `controls` says when the accessible name may
/// embed one. Rich `[contenteditable]` documents remain readable while
/// `<input>`, `<textarea>`, `<select>`, and password, hidden, card, and
/// one-time-code fields stay skipped/redacted. Text the user cannot see is
/// skipped, and elements inside same-origin iframes shift their boxes into
/// top-page coordinates.
pub(super) const READ_ELEMENT: &str = r#"function (viewportRelative) {
  const root = this;
  if (!root || root.nodeType !== 1) return null;
  const doc = root.ownerDocument || document;
  const win = doc.defaultView || window;
  const step = (node) => {
    const tag = CSS.escape(node.localName);
    if (!node.parentElement) return tag;
    const same = [...node.parentElement.children].filter((sibling) => sibling.localName === node.localName);
    return same.length === 1 ? tag : `:nth-child(${same.indexOf(node) + 1} of ${tag})`;
  };
  const anchored = [], positional = [];
  let anchor = false;
  for (let node = root; node && positional.length < 16; ) {
    positional.unshift(step(node));
    if (!anchor) {
      const scope = node.getRootNode ? node.getRootNode() : doc;
      if (/^[A-Za-z][\w-]{0,63}$/.test(node.id) && scope.querySelectorAll && scope.querySelectorAll(`#${node.id}`).length === 1) {
        anchored.unshift(`#${node.id}`);
        anchor = true;
      } else anchored.unshift(step(node));
    }
    node = node.parentElement || (node.getRootNode && node.getRootNode().host) || null;
  }
  const control = 'input, textarea, select';
  const skip = `${control}, option, script, style, noscript, template, [aria-hidden="true"]`;
  const sensitiveAutocomplete = (el) =>
    /(^|\s)(cc-|one-time-code|current-password|new-password)/.test((el.getAttribute('autocomplete') || '').toLowerCase());
  const isSensitiveNode = (el) =>
    (el.localName === 'input' && (el.type === 'password' || el.type === 'hidden')) || sensitiveAutocomplete(el);
  const hasSensitiveAncestor = (el) => {
    for (let cur = el; cur; cur = cur.parentElement) {
      if (isSensitiveNode(cur)) return true;
    }
    return false;
  };
  const labels = [...(root.labels || []), ...(root.getAttribute('aria-labelledby') || '').split(/\s+/).map((id) => id && doc.getElementById(id))];
  const controls = !!root.querySelector(control)
    || labels.some((label) => label && [label, ...label.querySelectorAll(control)].some((node) => node !== root && node.matches(control)));
  const sensitive = hasSensitiveAncestor(root);
  const vv = win.visualViewport;
  const seen = { left: vv.offsetLeft, top: vv.offsetTop, right: vv.offsetLeft + vv.width, bottom: vv.offsetTop + vv.height };
  const rect = root.getBoundingClientRect();
  const meets = (a, b) => a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;
  const alpha = (color) => color === 'transparent' ? 0 : parseFloat((color.match(/^rgba\(.*,\s*([\d.]+)\)$|\/\s*([\d.]+)\)$/) || []).slice(1).find(Boolean) ?? '1');
  const range = doc.createRange();
  const pieces = [];
  let length = 0;
  if (!sensitive) {
    const walker = doc.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node && length < 4096; node = walker.nextNode()) {
      const parent = node.parentElement;
      if (!parent || parent.closest(skip) || hasSensitiveAncestor(parent)) continue;
      if (!parent.checkVisibility({ visibilityProperty: true, opacityProperty: true, contentVisibilityAuto: true })) continue;
      const style = win.getComputedStyle(parent);
      if (parseFloat(style.fontSize) < 2 || alpha(style.color) < 0.1 || alpha(style.webkitTextFillColor) < 0.1) continue;
      range.selectNodeContents(node);
      const box = range.getBoundingClientRect();
      if (box.width === 0 || box.height === 0 || !meets(box, seen) || !meets(box, rect)) continue;
      const text = node.data.replace(/\s+/g, ' ').trim();
      if (text) { pieces.push(text); length += text.length + 1; }
    }
  }
  let topWin = win;
  let offsetX = 0;
  let offsetY = 0;
  try {
    while (topWin !== topWin.parent && topWin.frameElement) {
      const frameEl = topWin.frameElement;
      const frameRect = frameEl.getBoundingClientRect();
      const frameStyle = topWin.parent.getComputedStyle(frameEl);
      offsetX += frameRect.left + (parseFloat(frameStyle.borderLeftWidth) || 0) + (parseFloat(frameStyle.paddingLeft) || 0);
      offsetY += frameRect.top + (parseFloat(frameStyle.borderTopWidth) || 0) + (parseFloat(frameStyle.paddingTop) || 0);
      topWin = topWin.parent;
    }
  } catch {}
  const topVv = topWin.visualViewport;
  const topDoc = topWin.document;
  const scrollOffsetX = viewportRelative ? 0 : topWin.scrollX;
  const scrollOffsetY = viewportRelative ? 0 : topWin.scrollY;
  return {
    selector: anchored.join(' > '),
    positional: positional.join(' > '),
    text: pieces.join(' ').slice(0, 4096),
    sensitive,
    controls,
    title: (topDoc.title || '').slice(0, 1024),
    rect: { x: rect.left + offsetX + scrollOffsetX, y: rect.top + offsetY + scrollOffsetY, width: rect.width, height: rect.height },
    viewport: { x: topVv.pageLeft, y: topVv.pageTop, width: topWin.innerWidth / topVv.scale, height: topWin.innerHeight / topVv.scale, clientWidth: topVv.width, clientHeight: topVv.height, scale: topWin.devicePixelRatio * topVv.scale },
  };
}"#;

pub(crate) struct PickedNode {
    pub page: PageElement,
    pub role: String,
    pub name: String,
    pub frame: Frame,
}

impl<T: CdpTransport> CdpPort<T> {
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "tests call the main-session convenience form")
    )]
    pub(crate) fn pick_element(&self, backend_node_id: u64) -> Result<PickedNode, BrowserFailure> {
        self.pick_element_in_session(backend_node_id, None)
    }

    pub(crate) fn pick_element_in_session(
        &self,
        backend_node_id: u64,
        session_id: Option<&str>,
    ) -> Result<PickedNode, BrowserFailure> {
        let before = self.stamp()?;
        let deadline = Instant::now() + READ_TIMEOUT;
        let picked = match session_id.filter(|id| !id.is_empty()) {
            Some(sid) => {
                self.read_oopif_element(sid, backend_node_id, before.navigation_id, deadline)
            }
            None => self.read_element(backend_node_id, before.navigation_id),
        };
        let picked = picked.and_then(|(page, role, name)| {
            self.pause_inspect()?;
            let frame = self.capture_frame()?;
            if self.stamp()? != before {
                return Err(BrowserFailure::StaleHandle);
            }
            Ok(PickedNode {
                page,
                role,
                name,
                frame,
            })
        });
        if picked.is_err() {
            let _ = self.start_inspect();
        }
        picked
    }

    fn read_element(
        &self,
        backend_node_id: u64,
        navigation: u64,
    ) -> Result<(PageElement, String, String), BrowserFailure> {
        let deadline = Instant::now() + READ_TIMEOUT;
        let value = match self.in_agent_world(Some(navigation), true, deadline, |context, _| {
            self.resolve_and_read_element(backend_node_id, context, deadline)
        }) {
            Ok(value) => value,
            Err(BrowserFailure::Unavailable) => {
                self.resolve_in_child_frames(backend_node_id, deadline)?
            }
            Err(error) => return Err(error),
        };
        if value.get("exceptionDetails").is_some() {
            return Err(BrowserFailure::Unavailable);
        }
        let page: PageElement = serde_json::from_value(value["result"]["value"].clone())
            .map_err(|_| BrowserFailure::StaleHandle)?;
        if !page.viewport.admitted() {
            return Err(BrowserFailure::Unavailable);
        }
        let (role, name) = match self.read(
            "Accessibility.getPartialAXTree",
            json!({"backendNodeId": backend_node_id, "fetchRelatives": false}),
            deadline,
        ) {
            Ok(tree) => {
                let node = &tree["nodes"][0];
                let text = |field: &str| node[field]["value"].as_str().unwrap_or("").to_owned();
                (text("role"), text("name"))
            }
            Err(_) => (String::new(), String::new()),
        };
        Ok((page, role, name))
    }

    fn resolve_and_read_element(
        &self,
        backend_node_id: u64,
        context: u64,
        deadline: Instant,
    ) -> Result<Value, BrowserFailure> {
        let resolved = self.read(
            "DOM.resolveNode",
            json!({"backendNodeId": backend_node_id, "executionContextId": context}),
            deadline,
        )?;
        let object = resolved["object"]["objectId"]
            .as_str()
            .ok_or(BrowserFailure::StaleHandle)?;
        let result = self.read(
            "Runtime.callFunctionOn",
            json!({"objectId": object, "functionDeclaration": READ_ELEMENT, "returnByValue": true}),
            deadline,
        );
        let _ = self.read(
            "Runtime.releaseObject",
            json!({"objectId": object}),
            deadline,
        );
        result
    }

    fn resolve_in_child_frames(
        &self,
        backend_node_id: u64,
        deadline: Instant,
    ) -> Result<Value, BrowserFailure> {
        for frame_id in self.child_frame_ids(deadline)? {
            let Ok(context) = self.create_isolated_world_for_frame(&frame_id, deadline) else {
                continue;
            };
            if let Ok(value) = self.resolve_and_read_element(backend_node_id, context, deadline)
                && value.get("exceptionDetails").is_none()
                && !value["result"]["value"].is_null()
            {
                return Ok(value);
            }
        }
        Err(BrowserFailure::Unavailable)
    }

    /// DOM and the overlay stay enabled so `start_inspect` resumes hovering. The
    /// outline goes one round trip after hovering ends, as in `stop_inspect`, so
    /// the frozen frame never shows it.
    fn pause_inspect(&self) -> Result<(), BrowserFailure> {
        self.pause_oopif_inspect();
        let deadline = Instant::now() + READ_TIMEOUT;
        self.read(
            "Overlay.setInspectMode",
            json!({"mode": "none", "highlightConfig": {}}),
            deadline,
        )?;
        self.read("Overlay.hideHighlight", json!({}), deadline)?;
        self.read(HIDE_OUTLINE.0, json!({}), deadline).map(drop)
    }

    /// No clip, so no CSS px to device px conversion can apply page zoom,
    /// display scaling or pinch zoom twice.
    pub(super) fn capture_frame(&self) -> Result<Frame, BrowserFailure> {
        let deadline = Instant::now() + READ_TIMEOUT;
        for quality in [85, 60, 40] {
            let params = json!({
                "format": "jpeg",
                "quality": quality,
                "fromSurface": true,
                "captureBeyondViewport": false,
            });
            let response = match self.transport.observe(
                "Page.captureScreenshot",
                &params.to_string(),
                FRAME_BYTES + 4096,
                left(deadline)?,
            ) {
                Err(BrowserFailure::Capacity) => continue,
                response => response?,
            };
            let response: Value =
                serde_json::from_str(&response).map_err(|_| BrowserFailure::Unavailable)?;
            let data = response["data"]
                .as_str()
                .filter(|data| data.len() <= FRAME_BYTES)
                .ok_or(BrowserFailure::Unavailable)?;
            let (width, height) = jpeg_size(data).ok_or(BrowserFailure::Unavailable)?;
            return Ok(Frame {
                jpeg_base64: data.to_owned(),
                width,
                height,
            });
        }
        Err(BrowserFailure::Capacity)
    }

    fn read(
        &self,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value, BrowserFailure> {
        let response =
            self.transport
                .observe(method, &params.to_string(), ELEMENT_BYTES, left(deadline)?)?;
        serde_json::from_str(&response).map_err(|_| BrowserFailure::Unavailable)
    }
}

pub(crate) fn inspected_node(payload: &str) -> Option<u64> {
    if payload.len() > 4096 {
        return None;
    }
    serde_json::from_str::<Value>(payload).ok()?["backendNodeId"]
        .as_u64()
        .filter(|id| *id > 0)
}

fn jpeg_size(data: &str) -> Option<(u32, u32)> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let bytes = STANDARD.decode(data).ok()?;
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut at = 2;
    loop {
        let (&[0xFF, marker], rest) = bytes.get(at..)?.split_first_chunk::<2>()? else {
            return None;
        };
        let length = usize::from(u16::from_be_bytes(*rest.first_chunk::<2>()?));
        // SOF0 to SOF15, leaving out DHT (C4), JPG (C8) and DAC (CC).
        if (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            let header = rest.get(3..7)?;
            let side = |at: usize| u32::from(u16::from_be_bytes([header[at], header[at + 1]]));
            return Some((side(2), side(0))).filter(|(width, height)| *width > 0 && *height > 0);
        }
        at += 2 + length;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_element_allows_contenteditable_while_skipping_form_controls() {
        assert!(READ_ELEMENT.contains("const control = 'input, textarea, select';"));
        assert!(!READ_ELEMENT.contains("contenteditable"));
        assert!(READ_ELEMENT.contains("one-time-code|current-password|new-password"));
    }

    #[test]
    fn pick_element_resolves_child_frame_nodes_in_isolated_world() {
        use crate::browser::devtools::{snapshot::DocumentStamp, transport::Settled};
        use std::sync::Mutex;

        struct IframeTransport {
            calls: Mutex<Vec<String>>,
        }

        impl CdpTransport for IframeTransport {
            fn call(
                &self,
                _: &str,
                _: &str,
                _: usize,
                _: Duration,
            ) -> Result<String, BrowserFailure> {
                unreachable!("element pick must stay permitless")
            }

            fn observe(
                &self,
                method: &str,
                params: &str,
                _: usize,
                _: Duration,
            ) -> Result<String, BrowserFailure> {
                self.calls.lock().unwrap().push(method.to_owned());
                let params: Value = serde_json::from_str(params).unwrap();
                match method {
                    "Target.getTargetInfo" => {
                        Ok(json!({"targetInfo": {"targetId": "main"}}).to_string())
                    }
                    "Page.createIsolatedWorld" => {
                        let id = if params["frameId"] == "main" { 10 } else { 20 };
                        Ok(json!({"executionContextId": id}).to_string())
                    }
                    "Page.getFrameTree" => Ok(json!({
                        "frameTree": {
                            "frame": {"id": "main"},
                            "childFrames": [{"frame": {"id": "iframe-1"}}]
                        }
                    })
                    .to_string()),
                    "DOM.resolveNode" if params["executionContextId"] == 10 => {
                        Err(BrowserFailure::Unavailable)
                    }
                    "DOM.resolveNode" if params["executionContextId"] == 20 => {
                        Ok(json!({"object": {"objectId": "obj-child"}}).to_string())
                    }
                    "Runtime.evaluate" => Ok(r#"{"result":{"value":0}}"#.into()),
                    "Runtime.callFunctionOn" => Ok(json!({
                        "result": {
                            "value": {
                                "selector": "#doc > h2",
                                "positional": "html > body > div > h2",
                                "text": "Editable Heading",
                                "sensitive": false,
                                "controls": false,
                                "title": "Parent Doc",
                                "rect": {"x": 120.0, "y": 240.0, "width": 300.0, "height": 32.0},
                                "viewport": {
                                    "x": 0.0, "y": 0.0,
                                    "width": 1200.0, "height": 800.0,
                                    "clientWidth": 1200.0, "clientHeight": 800.0,
                                    "scale": 1.0
                                }
                            }
                        }
                    })
                    .to_string()),
                    "Runtime.releaseObject" => Ok("{}".into()),
                    "Accessibility.getPartialAXTree" => Ok(json!({
                        "nodes": [{
                            "role": {"value": "heading"},
                            "name": {"value": "Editable Heading"}
                        }]
                    })
                    .to_string()),
                    "Overlay.setInspectMode" | "Overlay.hideHighlight" | "Overlay.setShowHinge" => {
                        Ok("{}".into())
                    }
                    "Page.captureScreenshot" => {
                        use base64::{Engine, engine::general_purpose::STANDARD};
                        let jpeg = [
                            0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x03, 0x20, 0x04, 0xB0, 0x03,
                        ];
                        Ok(json!({"data": STANDARD.encode(jpeg)}).to_string())
                    }
                    other => panic!("unexpected CDP method: {other}"),
                }
            }

            fn stamp(&self) -> Result<DocumentStamp, BrowserFailure> {
                Ok(DocumentStamp {
                    navigation_id: 1,
                    generation: 1,
                })
            }

            fn issued(&self) -> bool {
                false
            }

            fn settled(&self, _: DocumentStamp) -> Result<Option<Settled>, BrowserFailure> {
                Ok(None)
            }
        }

        let port = CdpPort::new(IframeTransport {
            calls: Mutex::new(Vec::new()),
        });
        let picked = port.pick_element(99).expect("child frame pick succeeds");
        assert_eq!(picked.page.text, "Editable Heading");
        assert_eq!(picked.role, "heading");
        assert_eq!(picked.name, "Editable Heading");
        assert_eq!(picked.page.rect.x, 120.0);
        assert_eq!(picked.page.rect.y, 240.0);
    }

    #[test]
    fn a_click_report_names_one_positive_backend_node() {
        assert_eq!(inspected_node(r#"{"backendNodeId":42}"#), Some(42));
        assert_eq!(inspected_node(r#"{"backendNodeId":0}"#), None);
        assert_eq!(inspected_node(r#"{"nodeId":42}"#), None);
        assert_eq!(inspected_node("not json"), None);
        let padded = format!(r#"{{"backendNodeId":42,"pad":"{}"}}"#, "x".repeat(4096));
        assert_eq!(inspected_node(&padded), None);
    }

    #[test]
    fn the_frame_size_is_read_from_the_jpeg_header() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        // SOI, an APP0 segment to skip, then SOF0 for 780x436.
        let jpeg = [
            0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x4A, 0x46, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x01,
            0xB4, 0x03, 0x0C, 0x03,
        ];
        assert_eq!(jpeg_size(&STANDARD.encode(jpeg)), Some((780, 436)));
        assert_eq!(jpeg_size(&STANDARD.encode(&jpeg[..12])), None);
        assert_eq!(jpeg_size(&STANDARD.encode([0x89, b'P', b'N', b'G'])), None);
        assert_eq!(jpeg_size("/9j/<img"), None);
    }
}
