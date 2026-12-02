use std::time::Instant;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    acp::browser::BrowserFailure,
    browser::annotate::element::{PageElement, Viewport},
};

use super::{
    CdpPort, CdpTransport,
    select::{ELEMENT_BYTES, PickedNode, READ_TIMEOUT},
    world::left,
};

/// Reads the user's active text selection on any web page (including rich
/// `contenteditable` docs such as Claude Docs, Notion, Google Docs, TipTap,
/// and accessible same-origin `<iframe>`s) while strictly blocking form
/// controls (`<input>`, `<textarea>`, `<select>`) and password, hidden, card,
/// and one-time-code fields.
const READ_SELECTION: &str = r#"((viewportRelative) => {
  const MAX_DEPTH = 4;
  const MAX_FRAMES = 16;
  let visited = 0;
  let hasInaccessibleFrame = false;
  const topWin = window;
  const topVv = topWin.visualViewport;
  const topDoc = topWin.document;
  const topViewport = {
    x: topVv.pageLeft,
    y: topVv.pageTop,
    width: topWin.innerWidth / topVv.scale,
    height: topWin.innerHeight / topVv.scale,
    clientWidth: topVv.width,
    clientHeight: topVv.height,
    scale: topWin.devicePixelRatio * topVv.scale,
  };
  const topTitle = (topDoc.title || '').slice(0, 1024);
  const sensitiveAutocomplete = (el) =>
    /(^|\s)(cc-|one-time-code|current-password|new-password)/.test((el.getAttribute('autocomplete') || '').toLowerCase());
  const isSensitiveNode = (el) =>
    (el.localName === 'input' && (el.type === 'password' || el.type === 'hidden')) || sensitiveAutocomplete(el);
  const isControlOrSensitive = (el) =>
    el.localName === 'input' || el.localName === 'textarea' || el.localName === 'select' || isSensitiveNode(el);
  const hasBlockedAncestor = (node) => {
    let cur = node && node.nodeType === 1 ? node : node && node.parentElement;
    for (; cur; cur = cur.parentElement) {
      if (isControlOrSensitive(cur)) return true;
    }
    return false;
  };
  const normalizeText = (raw) =>
    raw
      .replace(/\r\n?/g, '\n')
      .split('\n')
      .map((line) => line.replace(/[^\S\n]+/g, ' ').trim())
      .join('\n')
      .replace(/\n{3,}/g, '\n\n')
      .trim();
  const buildSelectors = (root, doc) => {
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
    return { selector: anchored.join(' > '), positional: positional.join(' > ') };
  };
  const rangeRect = (range, root) => {
    const rects = [...range.getClientRects()].filter((r) => r.width > 0 && r.height > 0);
    if (rects.length > 0) {
      let left = Infinity, top = Infinity, right = -Infinity, bottom = -Infinity;
      for (const r of rects) {
        if (r.left < left) left = r.left;
        if (r.top < top) top = r.top;
        if (r.right > right) right = r.right;
        if (r.bottom > bottom) bottom = r.bottom;
      }
      return { left, top, width: right - left, height: bottom - top };
    }
    const r = range.getBoundingClientRect();
    return r.width > 0 && r.height > 0 ? r : root.getBoundingClientRect();
  };
  const readWindow = (win, offsetX, offsetY, depth) => {
    if (visited >= MAX_FRAMES) return null;
    visited += 1;
    let doc;
    try {
      doc = win.document;
    } catch {
      hasInaccessibleFrame = true;
      return null;
    }
    const active = doc.activeElement;
    if (active && isControlOrSensitive(active)) return null;
    const sel = win.getSelection && win.getSelection();
    if (sel && !sel.isCollapsed && sel.rangeCount > 0) {
      const text = normalizeText(sel.toString());
      if (text) {
        const range = sel.getRangeAt(0);
        let root = range.commonAncestorContainer;
        if (root && root.nodeType !== 1) root = root.parentElement;
        if (root && root.nodeType === 1) {
          if (hasBlockedAncestor(root) || hasBlockedAncestor(range.startContainer) || hasBlockedAncestor(range.endContainer)) {
            return null;
          }
          const candidates = root.querySelectorAll('input[type="password"], input[type="hidden"], [autocomplete]');
          for (const candidate of candidates) {
            if (isSensitiveNode(candidate) && range.intersectsNode(candidate)) return null;
          }
          const rect = rangeRect(range, root);
          const { selector, positional } = buildSelectors(root, doc);
          const scrollOffsetX = viewportRelative ? 0 : topWin.scrollX;
          const scrollOffsetY = viewportRelative ? 0 : topWin.scrollY;
          return {
            found: true,
            page: {
              selector,
              positional,
              text: text.slice(0, 4096),
              sensitive: false,
              controls: false,
              title: topTitle || (doc.title || '').slice(0, 1024),
              rect: {
                x: rect.left + offsetX + scrollOffsetX,
                y: rect.top + offsetY + scrollOffsetY,
                width: rect.width,
                height: rect.height,
              },
              viewport: topViewport,
            },
          };
        }
      }
    }
    if (depth >= MAX_DEPTH) return null;
    const frames = doc.querySelectorAll('iframe');
    for (const frame of frames) {
      if (visited >= MAX_FRAMES) break;
      let childWin;
      try {
        childWin = frame.contentWindow;
        void childWin.document;
      } catch {
        hasInaccessibleFrame = true;
        continue;
      }
      const fr = frame.getBoundingClientRect();
      const fs = win.getComputedStyle(frame);
      const childX = offsetX + fr.left + (parseFloat(fs.borderLeftWidth) || 0) + (parseFloat(fs.paddingLeft) || 0);
      const childY = offsetY + fr.top + (parseFloat(fs.borderTopWidth) || 0) + (parseFloat(fs.paddingTop) || 0);
      const nested = readWindow(childWin, childX, childY, depth + 1);
      if (nested) return nested;
    }
    return null;
  };
  const found = readWindow(topWin, 0, 0, 0);
  if (found) return found;
  if (!viewportRelative && hasInaccessibleFrame) {
    return { probeChildFrames: true, title: topTitle, viewport: topViewport };
  }
  return null;
})"#;

#[derive(Deserialize)]
#[serde(untagged)]
enum SelectionProbe {
    Found {
        found: bool,
        page: PageElement,
    },
    ProbeChildFrames {
        #[serde(rename = "probeChildFrames")]
        probe_child_frames: bool,
        title: String,
        viewport: Viewport,
    },
}

fn selection_label(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut snippet: String = flat.chars().take(48).collect();
    if flat.chars().count() > 48 {
        snippet.push('…');
    }
    snippet
}

fn content_origin(box_model: &Value) -> Option<(f64, f64)> {
    let quad = box_model["model"]["content"]
        .as_array()
        .or_else(|| box_model["model"]["border"].as_array())?;
    if quad.len() != 8 {
        return None;
    }
    let xs = quad
        .iter()
        .step_by(2)
        .map(Value::as_f64)
        .collect::<Option<Vec<_>>>()?;
    let ys = quad
        .iter()
        .skip(1)
        .step_by(2)
        .map(Value::as_f64)
        .collect::<Option<Vec<_>>>()?;
    let left = xs.into_iter().fold(f64::INFINITY, f64::min);
    let top = ys.into_iter().fold(f64::INFINITY, f64::min);
    (left.is_finite() && top.is_finite()).then_some((left, top))
}

impl<T: CdpTransport> CdpPort<T> {
    pub(crate) fn pick_text_selection(&self) -> Result<Option<PickedNode>, BrowserFailure> {
        let before = self.stamp()?;
        let deadline = Instant::now() + READ_TIMEOUT;
        let top_script = format!("{READ_SELECTION}(false)");
        let value = self.evaluate_in_agent_world(
            Some(before.navigation_id),
            &top_script,
            ELEMENT_BYTES,
            deadline,
        )?;
        let Some(page) = self.resolve_selection_probe(value, deadline)? else {
            return Ok(None);
        };
        if !page.viewport.admitted() || page.text.trim().is_empty() {
            return Ok(None);
        }
        let frame = self.capture_frame()?;
        if self.stamp()? != before {
            return Err(BrowserFailure::StaleHandle);
        }
        let name = selection_label(&page.text);
        Ok(Some(PickedNode {
            page,
            role: "text".to_owned(),
            name,
            frame,
        }))
    }

    fn resolve_selection_probe(
        &self,
        value: Value,
        deadline: Instant,
    ) -> Result<Option<PageElement>, BrowserFailure> {
        if value.is_null() {
            return Ok(None);
        }
        match serde_json::from_value::<SelectionProbe>(value)
            .map_err(|_| BrowserFailure::StaleHandle)?
        {
            SelectionProbe::Found { found: true, page } => Ok(Some(page)),
            SelectionProbe::Found { found: false, .. } => Ok(None),
            SelectionProbe::ProbeChildFrames {
                probe_child_frames: true,
                title,
                viewport,
            } => self.pick_child_frame_selection(&title, viewport, deadline),
            SelectionProbe::ProbeChildFrames {
                probe_child_frames: false,
                ..
            } => Ok(None),
        }
    }

    fn pick_child_frame_selection(
        &self,
        top_title: &str,
        top_viewport: Viewport,
        deadline: Instant,
    ) -> Result<Option<PageElement>, BrowserFailure> {
        if !top_viewport.admitted() {
            return Ok(None);
        }
        let child_script = format!("{READ_SELECTION}(true)");
        for frame_id in self.child_frame_ids(deadline)? {
            let Ok(context) = self.create_isolated_world_for_frame(&frame_id, deadline) else {
                continue;
            };
            let params =
                json!({"expression": child_script, "contextId": context, "returnByValue": true});
            let Ok(raw) = self.transport.observe(
                "Runtime.evaluate",
                &params.to_string(),
                ELEMENT_BYTES,
                left(deadline)?,
            ) else {
                continue;
            };
            let Ok(response) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            if response.get("exceptionDetails").is_some() {
                continue;
            }
            let Ok(SelectionProbe::Found {
                found: true,
                mut page,
            }) = serde_json::from_value::<SelectionProbe>(response["result"]["value"].clone())
            else {
                continue;
            };
            if let Some((frame_left, frame_top)) = self.frame_owner_offset(&frame_id, deadline) {
                page.rect.x += frame_left + top_viewport.x;
                page.rect.y += frame_top + top_viewport.y;
                page.viewport = top_viewport;
                if !top_title.is_empty() {
                    page.title = top_title.to_owned();
                }
                return Ok(Some(page));
            }
        }
        Ok(None)
    }

    fn frame_owner_offset(&self, frame_id: &str, deadline: Instant) -> Option<(f64, f64)> {
        let owner_raw = self
            .transport
            .observe(
                "DOM.getFrameOwner",
                &json!({"frameId": frame_id}).to_string(),
                4096,
                left(deadline).ok()?,
            )
            .ok()?;
        let owner: Value = serde_json::from_str(&owner_raw).ok()?;
        let backend_node_id = owner["backendNodeId"].as_u64()?;
        let model_raw = self
            .transport
            .observe(
                "DOM.getBoxModel",
                &json!({"backendNodeId": backend_node_id}).to_string(),
                16_384,
                left(deadline).ok()?,
            )
            .ok()?;
        let model: Value = serde_json::from_str(&model_raw).ok()?;
        content_origin(&model)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::browser::devtools::{snapshot::DocumentStamp, transport::Settled};

    #[test]
    fn truncates_long_selection_labels_cleanly_and_flattens_line_breaks() {
        assert_eq!(selection_label("Short highlight"), "Short highlight");
        assert_eq!(
            selection_label("First paragraph\n\nSecond line"),
            "First paragraph Second line"
        );
        let long = "No known exploitable vulnerability ships in the Sage app right now.";
        let label = selection_label(long);
        assert!(label.ends_with('…'));
        assert_eq!(label.chars().count(), 49);
    }

    #[test]
    fn child_frame_selection_shifts_rect_by_iframe_owner_content_box() {
        struct ChildFrameTransport {
            calls: Mutex<Vec<String>>,
        }

        impl CdpTransport for ChildFrameTransport {
            fn call(
                &self,
                _: &str,
                _: &str,
                _: usize,
                _: Duration,
            ) -> Result<String, BrowserFailure> {
                unreachable!("selection capture must stay permitless")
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
                            "childFrames": [{"frame": {"id": "child-1"}}]
                        }
                    })
                    .to_string()),
                    "Runtime.evaluate" if params["contextId"] == 10 => Ok(json!({
                        "result": {
                            "value": {
                                "probeChildFrames": true,
                                "title": "Parent doc",
                                "viewport": {
                                    "x": 0.0, "y": 50.0,
                                    "width": 1200.0, "height": 800.0,
                                    "clientWidth": 1200.0, "clientHeight": 800.0,
                                    "scale": 1.0
                                }
                            }
                        }
                    })
                    .to_string()),
                    "Runtime.evaluate" if params["contextId"] == 20 => Ok(json!({
                        "result": {
                            "value": {
                                "found": true,
                                "page": {
                                    "selector": "#doc > p",
                                    "positional": "html > body > div > p",
                                    "text": "Section 1\n\nHighlighted child text",
                                    "sensitive": false,
                                    "controls": false,
                                    "title": "Child frame",
                                    "rect": {"x": 12.0, "y": 18.0, "width": 200.0, "height": 44.0},
                                    "viewport": {
                                        "x": 0.0, "y": 0.0,
                                        "width": 600.0, "height": 400.0,
                                        "clientWidth": 600.0, "clientHeight": 400.0,
                                        "scale": 1.0
                                    }
                                }
                            }
                        }
                    })
                    .to_string()),
                    "DOM.getFrameOwner" => Ok(json!({"backendNodeId": 77}).to_string()),
                    "DOM.getBoxModel" => Ok(json!({
                        "model": {
                            "content": [100.0, 200.0, 700.0, 200.0, 700.0, 600.0, 100.0, 600.0]
                        }
                    })
                    .to_string()),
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

        let port = CdpPort::new(ChildFrameTransport {
            calls: Mutex::new(Vec::new()),
        });
        let picked = port
            .pick_text_selection()
            .expect("selection succeeds")
            .expect("selection present");
        assert_eq!(picked.page.text, "Section 1\n\nHighlighted child text");
        assert_eq!(picked.page.title, "Parent doc");
        assert_eq!(picked.name, "Section 1 Highlighted child text");
        assert_eq!(picked.page.rect.x, 112.0);
        assert_eq!(picked.page.rect.y, 268.0);
        assert_eq!(picked.page.viewport.y, 50.0);
    }
}
