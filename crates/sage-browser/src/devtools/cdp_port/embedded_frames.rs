use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::devtools::transport::{CdpTransport, OopifSession};
use crate::{BrowserFailure, redact_console, safe_page_text};

use super::CdpPort;
use super::world::left;

pub(crate) const MAX_EMBEDDED_FRAMES: usize = 4;
pub(crate) const OOPIF_CAPTURE_BUDGET: Duration = Duration::from_millis(1_500);
const OOPIF_PROBE_BUDGET: Duration = Duration::from_millis(750);
const OOPIF_CLEANUP_TIMEOUT: Duration = Duration::from_millis(500);
const OOPIF_RESULT_BYTES: usize = 16_384;
const FRAME_HEADER: &str = "[Embedded frame]\n";

pub(crate) const VISIBLE_TEXT_SCRIPT: &str = r#"(() => {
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
    pub(crate) fn capture_fallback_visible_text(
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

    pub(crate) fn capture_oopif_text(&self, max_bytes: usize, deadline: Instant) -> String {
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

    fn read_session(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
        max_bytes: usize,
        deadline: Instant,
    ) -> Result<Value, BrowserFailure> {
        let raw = self.transport.observe_session(
            session_id,
            method,
            &params.to_string(),
            max_bytes,
            left(deadline)?,
        )?;
        serde_json::from_str(&raw).map_err(|_| BrowserFailure::Unavailable)
    }

    fn oopif_world(
        &self,
        session_id: &str,
        target_id: Option<&str>,
        deadline: Instant,
    ) -> Result<u64, BrowserFailure> {
        let create = |frame_id: &str| {
            self.read_session(
                Some(session_id),
                "Page.createIsolatedWorld",
                json!({ "frameId": frame_id, "worldName": "sage-agent", "grantUniveralAccess": false }),
                4096,
                deadline,
            )?["executionContextId"]
                .as_u64()
                .ok_or(BrowserFailure::Unavailable)
        };
        if let Some(id) = target_id.filter(|id| !id.is_empty())
            && let Ok(ctx) = create(id)
        {
            return Ok(ctx);
        }
        let frame_id = self
            .read_session(
                Some(session_id),
                "Page.getFrameTree",
                json!({}),
                16_384,
                deadline,
            )?
            .pointer("/frameTree/frame/id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or(BrowserFailure::Unavailable)?
            .to_owned();
        create(&frame_id)
    }
}

pub(crate) fn format_embedded_frames(sections: &[String], max_bytes: usize) -> String {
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
