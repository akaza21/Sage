use std::time::{Duration, Instant};

use serde::Serialize;

use crate::acp::browser::{BrowserFailure, redact_console, redact_url, safe_page_text};

use super::super::snapshot::project;
use super::{CdpPort, CdpTransport, DevtoolsPort};

/// Bounded visible-text fallback used when a large DOM (such as github.com)
/// exceeds the AX-tree capacity ceiling. Skips scripts, styles, form inputs,
/// and sensitive/hidden elements, returning at most 8192 characters for Rust
/// redaction and 4096-byte truncation.
const FALLBACK_VISIBLE_TEXT_SCRIPT: &str = r#"(() => {
  const root = document.body;
  if (!root) return "";
  const SKIP = new Set(["SCRIPT","STYLE","NOSCRIPT","TEMPLATE","SVG","IFRAME","OBJECT","EMBED","INPUT","TEXTAREA","SELECT","OPTION"]);
  const SENSITIVE = /password|cc-|card|cvv|cvc|csc|one-time-code/i;
  const MAX_NODES = 4000;
  const MAX_CHARS = 8192;
  const parts = [];
  let chars = 0;
  let visited = 0;
  const stack = [root];
  while (stack.length > 0 && visited < MAX_NODES && chars < MAX_CHARS) {
    const node = stack.pop();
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
    const children = node.childNodes;
    for (let i = children.length - 1; i >= 0; i -= 1) {
      stack.push(children[i]);
    }
  }
  return parts.join("\n").slice(0, MAX_CHARS);
})()"#;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CapturedPageContext {
    kind: &'static str,
    tab_id: String,
    url: String,
    title: String,
    text: String,
}

fn capture_fallback_visible_text<T: CdpTransport>(
    port: &CdpPort<T>,
    navigation_id: u64,
) -> Result<String, BrowserFailure> {
    let value = port.evaluate_in_agent_world(
        Some(navigation_id),
        FALLBACK_VISIBLE_TEXT_SCRIPT,
        16_384,
        Instant::now() + Duration::from_secs(5),
    )?;
    value
        .as_str()
        .map(str::to_owned)
        .ok_or(BrowserFailure::Unavailable)
}

/// Reads only while the page still shows `expected_revision`.
pub(crate) fn capture_page_context<T: CdpTransport>(
    port: &mut CdpPort<T>,
    tab_id: &str,
    expected_revision: &str,
    url: impl FnOnce() -> Result<String, String>,
) -> Result<CapturedPageContext, String> {
    let before = port.stamp().map_err(|_| "browser page unavailable")?;
    if before.generation.to_string() != expected_revision {
        return Err("browser page changed; retry".into());
    }
    let url = url()?;
    let (ax_text, used_fallback) = match port.snapshot() {
        Ok((snapshot_stamp, nodes)) => {
            if snapshot_stamp != before {
                return Err("browser page changed; retry".into());
            }
            let (text, _) = project(nodes).map_err(|_| "browser page snapshot unavailable")?;
            (text, false)
        }
        Err(BrowserFailure::Capacity) => {
            let text =
                capture_fallback_visible_text(port, before.navigation_id).map_err(|error| {
                    match error {
                        BrowserFailure::StaleHandle => "browser page changed; retry",
                        _ => "browser page snapshot unavailable",
                    }
                })?;
            (text, true)
        }
        Err(BrowserFailure::StaleHandle) => {
            return Err("browser page changed; retry".into());
        }
        Err(_) => return Err("browser page snapshot unavailable".into()),
    };
    let value = port
        .evaluate_in_agent_world(
            Some(before.navigation_id),
            "({title:document.title,selection:window.getSelection()?.toString().slice(0,2048) ?? ''})",
            16_384,
            Instant::now() + Duration::from_secs(5),
        )
        .map_err(|_| "browser page title unavailable")?;
    let title = value["title"]
        .as_str()
        .ok_or("browser page title unavailable")?;
    let selection = value["selection"].as_str().unwrap_or("");
    if port.stamp().map_err(|_| "browser page changed; retry")? != before {
        return Err("browser page changed; retry".into());
    }
    let mut text = String::new();
    if !selection.is_empty() {
        text.push_str("Selected text:\n");
        text.push_str(&safe_page_text(&redact_console(selection), 1024, true));
        text.push_str("\n\n");
    }
    text.push_str(if used_fallback {
        "Page visible text:\n"
    } else {
        "Page accessibility text:\n"
    });
    text.push_str(&safe_page_text(
        &redact_console(&ax_text),
        4096usize.saturating_sub(text.len()),
        true,
    ));
    let url = redact_url(&url);
    if url == "[redacted]" || url.len() > 2048 {
        return Err("browser page URL unavailable".into());
    }
    Ok(CapturedPageContext {
        kind: "browserPage",
        tab_id: tab_id.to_owned(),
        url,
        title: safe_page_text(&redact_console(title), 256, false),
        text,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use serde_json::{Value, json};

    use super::*;
    use crate::browser::devtools::{snapshot::DocumentStamp, transport::Settled};

    struct FakeTransport {
        stamp: DocumentStamp,
        ax_mode: AxMode,
        fallback_text: String,
        title: String,
        selection: String,
        ax_depths: Mutex<Vec<u64>>,
    }

    enum AxMode {
        AlwaysCapacity,
        CapacityAboveDepth(u64),
        Unavailable,
    }

    impl FakeTransport {
        fn new(ax_mode: AxMode, fallback_text: &str) -> Self {
            Self {
                stamp: DocumentStamp {
                    navigation_id: 7,
                    generation: 3,
                },
                ax_mode,
                fallback_text: fallback_text.to_owned(),
                title: "GitHub PR #42".to_owned(),
                selection: String::new(),
                ax_depths: Mutex::new(Vec::new()),
            }
        }
    }

    impl CdpTransport for FakeTransport {
        fn call(
            &self,
            method: &str,
            params: &str,
            _max_result_bytes: usize,
            _timeout: Duration,
        ) -> Result<String, BrowserFailure> {
            let parsed: Value = serde_json::from_str(params).unwrap();
            match method {
                "Accessibility.getFullAXTree" => {
                    let depth = parsed["depth"].as_u64().unwrap_or(0);
                    self.ax_depths.lock().unwrap().push(depth);
                    match self.ax_mode {
                        AxMode::AlwaysCapacity => Err(BrowserFailure::Capacity),
                        AxMode::CapacityAboveDepth(max_ok) if depth > max_ok => {
                            Err(BrowserFailure::Capacity)
                        }
                        AxMode::CapacityAboveDepth(_) => Ok(json!({
                            "nodes": [
                                {"nodeId": "root", "role": {"value": "RootWebArea"}, "childIds": ["n1"]},
                                {"nodeId": "n1", "backendDOMNodeId": 10, "role": {"value": "heading"}, "name": {"value": "Pull Request Overview"}}
                            ]
                        })
                        .to_string()),
                        AxMode::Unavailable => Err(BrowserFailure::Unavailable),
                    }
                }
                _ => Err(BrowserFailure::Unavailable),
            }
        }

        fn observe(
            &self,
            method: &str,
            params: &str,
            _max_result_bytes: usize,
            _timeout: Duration,
        ) -> Result<String, BrowserFailure> {
            let parsed: Value = serde_json::from_str(params).unwrap();
            match method {
                "Target.getTargetInfo" => {
                    Ok(json!({"targetInfo": {"targetId": "main"}}).to_string())
                }
                "Page.createIsolatedWorld" => Ok(json!({"executionContextId": 99}).to_string()),
                "Runtime.evaluate" => {
                    let expr = parsed["expression"].as_str().unwrap_or("");
                    if expr.contains("document.title") {
                        Ok(json!({
                            "result": {
                                "value": {
                                    "title": self.title,
                                    "selection": self.selection,
                                }
                            }
                        })
                        .to_string())
                    } else if expr.contains("document.body") {
                        Ok(json!({"result": {"value": self.fallback_text}}).to_string())
                    } else {
                        Ok(json!({"result": {"value": 0}}).to_string())
                    }
                }
                _ => Err(BrowserFailure::Unavailable),
            }
        }

        fn stamp(&self) -> Result<DocumentStamp, BrowserFailure> {
            Ok(self.stamp)
        }

        fn issued(&self) -> bool {
            true
        }

        fn settled(&self, _: DocumentStamp) -> Result<Option<Settled>, BrowserFailure> {
            unreachable!()
        }
    }

    #[test]
    fn capacity_ax_snapshot_falls_back_to_bounded_redacted_visible_text() {
        let secret_body = format!(
            "Repository overview\nAuthorization: Bearer supersecret1234567890\ntoken=ghp_1234567890abcdef1234567890abcdef1234\n{}",
            "visible ".repeat(1000)
        );
        let mut port = CdpPort::new(FakeTransport::new(AxMode::AlwaysCapacity, &secret_body));
        let captured = capture_page_context(&mut port, "browser-1", "3", || {
            Ok("https://github.com/org/repo/pull/42".into())
        })
        .expect("capacity AX tree should fall back cleanly");

        assert_eq!(*port.transport.ax_depths.lock().unwrap(), vec![16, 8, 4]);
        assert_eq!(captured.url, "https://github.com/org/repo/pull/42");
        assert_eq!(captured.title, "GitHub PR #42");
        assert!(captured.text.contains("Page visible text:\n"));
        assert!(captured.text.contains("Repository overview"));
        assert!(!captured.text.contains("supersecret1234567890"));
        assert!(!captured.text.contains("ghp_1234567890abcdef"));
        assert!(captured.text.contains("[redacted]"));
        assert!(captured.text.len() <= 4096);
    }

    #[test]
    fn snapshot_retries_shallower_ax_depth_before_fallback() {
        let mut port = CdpPort::new(FakeTransport::new(AxMode::CapacityAboveDepth(8), "unused"));
        let captured = capture_page_context(&mut port, "browser-1", "3", || {
            Ok("https://github.com/org/repo".into())
        })
        .expect("shallower AX depth should succeed");

        assert_eq!(*port.transport.ax_depths.lock().unwrap(), vec![16, 8]);
        assert!(captured.text.contains("Page accessibility text:\n"));
        assert!(captured.text.contains("Pull Request Overview"));
    }

    #[test]
    fn non_capacity_snapshot_failure_still_fails_closed() {
        let mut port = CdpPort::new(FakeTransport::new(AxMode::Unavailable, "should not use"));
        let err = capture_page_context(&mut port, "browser-1", "3", || {
            Ok("https://github.com/org/repo".into())
        })
        .err();
        assert_eq!(err.as_deref(), Some("browser page snapshot unavailable"));
    }
}
