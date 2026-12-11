use std::time::Instant;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::BrowserFailure;
use crate::element::{PageElement, Viewport};

use super::{
    CdpPort, CdpTransport,
    oopif::content_origin,
    select::{ELEMENT_BYTES, PickedNode, READ_TIMEOUT},
    world::left,
};

pub(crate) const READ_SELECTION: &str = r#"((viewportRelative) => {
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
  if (!viewportRelative) {
    return { probeChildFrames: true, hasInaccessibleFrame, title: topTitle, viewport: topViewport };
  }
  return null;
})"#;

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum SelectionProbe {
    Found {
        found: bool,
        page: PageElement,
    },
    ProbeChildFrames {
        #[serde(rename = "probeChildFrames")]
        probe_child_frames: bool,
        #[serde(rename = "hasInaccessibleFrame", default = "default_true")]
        has_inaccessible_frame: bool,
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

impl<T: CdpTransport> CdpPort<T> {
    pub fn pick_text_selection(&self) -> Result<Option<PickedNode>, BrowserFailure> {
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
                has_inaccessible_frame,
                title,
                viewport,
            } => {
                if has_inaccessible_frame
                    && let Some(page) =
                        self.pick_child_frame_selection(&title, viewport, deadline)?
                {
                    return Ok(Some(page));
                }
                self.probe_oopif_selection(&title, viewport, deadline)
            }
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
