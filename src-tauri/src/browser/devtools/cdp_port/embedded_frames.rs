//! Bounded, redacted visible-text extraction for embedded same-origin iframes
//! and cross-origin OOPIF child sessions (`snapshotPage` and `capture_page_context`).
//!
//! Safety invariants:
//! - Runs only in isolated worlds (`sage-agent`), never the page main world.
//! - Never emits child-frame `backendDOMNodeId`s into `SnapshotPage.nodes`.
//! - Skips scripts, styles, form inputs, hidden/aria-hidden, and sensitive fields.
//! - Redacts and strictly bounds all output within caller byte caps.
//! - Best-effort on OOPIFs: failing or unavailable frames never fail the snapshot.

use std::time::{Duration, Instant};

use serde_json::json;

use crate::{
    acp::browser::{BrowserFailure, redact_console, safe_page_text},
    browser::devtools::transport::{CdpTransport, OopifSession},
};

use super::CdpPort;

/// Maximum cross-origin OOPIF sessions read per snapshot.
pub(super) const MAX_EMBEDDED_FRAMES: usize = 4;
/// Total wall-clock budget for discovering and reading all OOPIFs in one snapshot.
pub(super) const OOPIF_CAPTURE_BUDGET: Duration = Duration::from_millis(1_500);
const OOPIF_PROBE_BUDGET: Duration = Duration::from_millis(750);
const OOPIF_CLEANUP_TIMEOUT: Duration = Duration::from_millis(500);
const OOPIF_RESULT_BYTES: usize = 16_384;
const FRAME_HEADER: &str = "[Embedded frame]\n";

/// Bounded visible-text walker shared by main-frame fallback extraction and
/// cross-origin OOPIF isolated-world reads.
///
/// Walks accessible same-origin `iframe.contentDocument?.body` subtrees up to
/// depth 2 and at most 4 frames while skipping scripts, styles, form controls,
/// hidden/aria-hidden subtrees, and password/sensitive elements.
pub(super) const VISIBLE_TEXT_SCRIPT: &str = r#"(() => {
  const root = document.body;
  if (!root) return "";
  const SKIP = new Set(["SCRIPT","STYLE","NOSCRIPT","TEMPLATE","SVG","OBJECT","EMBED","INPUT","TEXTAREA","SELECT","OPTION"]);
  const SENSITIVE = /password|cc-|card|cvv|cvc|csc|one-time-code/i;
  const MAX_NODES = 4000;
  const MAX_CHARS = 8192;
  const MAX_IFRAMES = 4;
  const MAX_IFRAME_DEPTH = 2;
  const parts = [];
  let chars = 0;
  let visited = 0;
  let iframes = 0;
  const stack = [[root, 0]];
  while (stack.length > 0 && visited < MAX_NODES && chars < MAX_CHARS) {
    const [node, depth] = stack.pop();
    visited += 1;
    if (node.nodeType === 3) {
      const value = (node.nodeValue || "").replace(/\s+/g, " ").trim();
      if (value) {
        parts.push(value);
        chars += value.length + 1;
      }
      continue;
    }
    if (node.nodeType !== 1) continue;
    const tag = node.tagName;
    if (SKIP.has(tag)) continue;
    if (node.hidden || node.getAttribute("aria-hidden") === "true") continue;
    const type = (node.getAttribute("type") || "").toLowerCase();
    if (type === "password" || type === "hidden") continue;
    const ac = node.getAttribute("autocomplete") || "";
    if (ac && SENSITIVE.test(ac)) continue;
    const st = node.style;
    if (st && (st.display === "none" || st.visibility === "hidden")) continue;
    if (typeof node.checkVisibility === "function" && !node.checkVisibility()) continue;
    if (tag === "IFRAME") {
      if (depth < MAX_IFRAME_DEPTH && iframes < MAX_IFRAMES) {
        try {
          const doc = node.contentDocument;
          if (doc && doc.body) {
            iframes += 1;
            stack.push([doc.body, depth + 1]);
          }
        } catch {}
      }
      continue;
    }
    const children = node.childNodes;
    for (let i = children.length - 1; i >= 0; i -= 1) {
      stack.push([children[i], depth]);
    }
  }
  return parts.join("\n").slice(0, MAX_CHARS);
})()"#;

struct OopifProbeGuard<'a, T: CdpTransport> {
    transport: &'a T,
    sessions: Vec<OopifSession>,
    probed: bool,
}

impl<T: CdpTransport> Drop for OopifProbeGuard<'_, T> {
    fn drop(&mut self) {
        if self.probed {
            self.transport
                .finish_oopif_probe(&self.sessions, OOPIF_CLEANUP_TIMEOUT);
        }
    }
}

impl<T: CdpTransport> CdpPort<T> {
    pub(super) fn capture_fallback_visible_text(
        &self,
        navigation_id: u64,
    ) -> Result<String, BrowserFailure> {
        let value = self.evaluate_in_agent_world(
            Some(navigation_id),
            VISIBLE_TEXT_SCRIPT,
            OOPIF_RESULT_BYTES,
            Instant::now() + Duration::from_secs(5),
        )?;
        value
            .as_str()
            .map(str::to_owned)
            .ok_or(BrowserFailure::Unavailable)
    }

    /// Best-effort capture of redacted, bounded visible text from cross-origin
    /// OOPIF child frames. Never fails the overall snapshot if probing or any
    /// individual child frame is unavailable.
    pub(super) fn capture_oopif_text(&self, max_bytes: usize, deadline: Instant) -> String {
        if max_bytes == 0 || Instant::now() >= deadline || self.transport.stopped() {
            return String::new();
        }
        let active = self.transport.oopif_sessions();
        let guard = if !active.is_empty() {
            OopifProbeGuard {
                transport: &self.transport,
                sessions: active,
                probed: false,
            }
        } else if !self.transport.annotating() {
            let probe_timeout = deadline
                .saturating_duration_since(Instant::now())
                .min(OOPIF_PROBE_BUDGET);
            if probe_timeout.is_zero() {
                return String::new();
            }
            let Ok(discovered) = self.transport.probe_oopifs(probe_timeout) else {
                return String::new();
            };
            OopifProbeGuard {
                transport: &self.transport,
                sessions: discovered,
                probed: true,
            }
        } else {
            return String::new();
        };

        if guard.sessions.is_empty() {
            return String::new();
        }

        let mut sections = Vec::new();
        let mut total_bytes = 0usize;
        for session in guard.sessions.iter().take(MAX_EMBEDDED_FRAMES) {
            if Instant::now() >= deadline || self.transport.stopped() || total_bytes >= max_bytes {
                break;
            }
            let remaining = max_bytes.saturating_sub(total_bytes);
            if let Some(text) = self.read_oopif_visible_text(session, remaining, deadline) {
                total_bytes = total_bytes
                    .saturating_add(FRAME_HEADER.len())
                    .saturating_add(text.len())
                    .saturating_add(2);
                sections.push(text);
            }
        }
        format_embedded_frames(&sections, max_bytes)
    }

    fn read_oopif_visible_text(
        &self,
        session: &OopifSession,
        max_bytes: usize,
        deadline: Instant,
    ) -> Option<String> {
        let context = self
            .oopif_world(&session.session_id, Some(&session.target_id), deadline)
            .ok()?;
        let response = self
            .read_session(
                Some(&session.session_id),
                "Runtime.evaluate",
                json!({
                    "expression": VISIBLE_TEXT_SCRIPT,
                    "contextId": context,
                    "returnByValue": true
                }),
                OOPIF_RESULT_BYTES,
                deadline,
            )
            .ok()?;
        if response.get("exceptionDetails").is_some() {
            return None;
        }
        let raw = response["result"]["value"].as_str()?;
        let cleaned = safe_page_text(&redact_console(raw), max_bytes, true);
        (!cleaned.is_empty()).then_some(cleaned)
    }
}

pub(super) fn format_embedded_frames(sections: &[String], max_bytes: usize) -> String {
    let mut out = String::new();
    for section in sections {
        if section.is_empty() {
            continue;
        }
        let prefix = if out.is_empty() {
            FRAME_HEADER
        } else {
            "\n\n[Embedded frame]\n"
        };
        let remaining = max_bytes.saturating_sub(out.len().saturating_add(prefix.len()));
        if remaining == 0 {
            break;
        }
        let slice = safe_page_text(section, remaining, true);
        if !slice.is_empty() {
            out.push_str(prefix);
            out.push_str(&slice);
        }
    }
    out
}

/// Combines main-frame text and already-redacted embedded-frame text within
/// `max_bytes`, reserving up to half the budget for embedded frames only when
/// embedded-frame text is non-empty.
pub(crate) fn combine_snapshot_text(main: String, embedded: &str, max_bytes: usize) -> String {
    if embedded.is_empty() {
        return truncate_utf8(&main, max_bytes).to_owned();
    }
    let sep = if main.is_empty() { "" } else { "\n\n" };
    let reserve = embedded.len().saturating_add(sep.len()).min(max_bytes / 2);
    let main_cap = max_bytes.saturating_sub(reserve);
    let mut out = if main.len() > main_cap {
        truncate_utf8(&main, main_cap).to_owned()
    } else {
        main
    };
    append_embedded_text(&mut out, embedded, max_bytes);
    out
}

fn append_embedded_text(base: &mut String, embedded: &str, max_bytes: usize) {
    if embedded.is_empty() || base.len() >= max_bytes {
        return;
    }
    let sep = if base.is_empty() { "" } else { "\n\n" };
    let remaining = max_bytes.saturating_sub(base.len().saturating_add(sep.len()));
    if remaining == 0 {
        return;
    }
    let slice = truncate_utf8(embedded, remaining);
    if !slice.is_empty() {
        base.push_str(sep);
        base.push_str(slice);
    }
}

fn truncate_utf8(value: &str, max_bytes: usize) -> &str {
    let mut end = value.len().min(max_bytes);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}
