use std::time::Instant;

use crate::{acp::browser::BrowserFailure, browser::annotate::element::PageElement};

use super::{
    CdpPort, CdpTransport,
    select::{ELEMENT_BYTES, PickedNode, READ_TIMEOUT},
};

/// Reads the user's active text selection on any web page (including rich
/// `contenteditable` docs such as Claude Docs, Notion, Google Docs, or GitHub)
/// while still blocking password, hidden, card, and one-time-code inputs.
const READ_SELECTION: &str = r#"(() => {
  const sel = window.getSelection();
  if (!sel || sel.isCollapsed || sel.rangeCount === 0) return null;
  const text = sel.toString().replace(/\s+/g, ' ').trim();
  if (!text) return null;
  const range = sel.getRangeAt(0);
  let root = range.commonAncestorContainer;
  if (root && root.nodeType !== 1) root = root.parentElement;
  if (!(root instanceof Element)) return null;
  const step = (node) => {
    const tag = CSS.escape(node.localName);
    if (!node.parentElement) return tag;
    const same = [...node.parentElement.children].filter((sibling) => sibling.localName === node.localName);
    return same.length === 1 ? tag : `:nth-child(${same.indexOf(node) + 1} of ${tag})`;
  };
  const anchored = [], positional = [];
  let anchor = false;
  for (let node = root; node && positional.length < 16; node = node.parentElement) {
    positional.unshift(step(node));
    if (anchor) continue;
    if (/^[A-Za-z][\w-]{0,63}$/.test(node.id) && document.querySelectorAll(`#${node.id}`).length === 1) {
      anchored.unshift(`#${node.id}`);
      anchor = true;
    } else anchored.unshift(step(node));
  }
  const autocomplete = (root.getAttribute('autocomplete') || '').toLowerCase();
  const sensitive =
    (root instanceof HTMLInputElement && (root.type === 'password' || root.type === 'hidden')) ||
    Boolean(root.closest('input[type="password"], input[type="hidden"]')) ||
    /(^|\s)(cc-|one-time-code|current-password|new-password)/.test(autocomplete);
  let rect = range.getBoundingClientRect();
  if (rect.width === 0 || rect.height === 0) {
    rect = [...range.getClientRects()].find((r) => r.width > 0 && r.height > 0) || root.getBoundingClientRect();
  }
  const vv = visualViewport;
  return {
    selector: anchored.join(' > '),
    positional: positional.join(' > '),
    text: text.slice(0, 2048),
    sensitive,
    controls: false,
    title: document.title.slice(0, 1024),
    rect: { x: rect.left + scrollX, y: rect.top + scrollY, width: rect.width, height: rect.height },
    viewport: {
      x: vv.pageLeft,
      y: vv.pageTop,
      width: innerWidth / vv.scale,
      height: innerHeight / vv.scale,
      clientWidth: vv.width,
      clientHeight: vv.height,
      scale: devicePixelRatio * vv.scale,
    },
  };
})()"#;

fn selection_label(text: &str) -> String {
    let mut snippet: String = text.chars().take(48).collect();
    if text.chars().count() > 48 {
        snippet.push('…');
    }
    snippet
}

impl<T: CdpTransport> CdpPort<T> {
    pub(crate) fn pick_text_selection(&self) -> Result<Option<PickedNode>, BrowserFailure> {
        let before = self.stamp()?;
        let deadline = Instant::now() + READ_TIMEOUT;
        let value = self.evaluate_in_agent_world(
            Some(before.navigation_id),
            READ_SELECTION,
            ELEMENT_BYTES,
            deadline,
        )?;
        if value.is_null() {
            return Ok(None);
        }
        let page: PageElement =
            serde_json::from_value(value).map_err(|_| BrowserFailure::StaleHandle)?;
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
}

#[cfg(test)]
mod tests {
    use super::selection_label;

    #[test]
    fn truncates_long_selection_labels_cleanly() {
        assert_eq!(selection_label("Short highlight"), "Short highlight");
        let long = "No known exploitable vulnerability ships in the Sage app right now.";
        let label = selection_label(long);
        assert!(label.ends_with('…'));
        assert_eq!(label.chars().count(), 49);
    }
}
