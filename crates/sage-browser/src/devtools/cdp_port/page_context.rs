use std::time::{Duration, Instant};

use serde::Serialize;

pub(crate) use crate::error::PageCaptureError;
use crate::{BrowserFailure, redact_console, redact_url, safe_page_text};

use super::super::snapshot::project;
use super::{CdpPort, CdpTransport, DevtoolsPort, embedded_frames};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CapturedPageContext {
    kind: &'static str,
    tab_id: String,
    url: String,
    title: String,
    text: String,
}

#[cfg(test)]
impl CapturedPageContext {
    pub fn text(&self) -> &str {
        &self.text
    }
}

pub fn capture_page_context<T: CdpTransport, E: std::fmt::Display>(
    port: &mut CdpPort<T>,
    tab_id: &str,
    expected_revision: &str,
    url: impl FnOnce() -> Result<String, E>,
) -> Result<CapturedPageContext, PageCaptureError> {
    use PageCaptureError as P;
    let before = port
        .stamp()
        .map_err(|_| P::Unavailable("browser page unavailable"))?;
    if before.generation.to_string() != expected_revision {
        return Err(P::PageChanged);
    }
    let url = url().map_err(|error| P::UrlLookup(error.to_string()))?;
    let (ax_text, used_fallback) = match port.snapshot() {
        Ok((snapshot_stamp, nodes)) => {
            if snapshot_stamp != before {
                return Err(P::PageChanged);
            }
            let (text, _) =
                project(nodes).map_err(|_| P::Unavailable("browser page snapshot unavailable"))?;
            (text, false)
        }
        Err(BrowserFailure::Capacity) => {
            let text = port
                .capture_fallback_visible_text(before.navigation_id)
                .map_err(|error| match error {
                    BrowserFailure::StaleHandle => P::PageChanged,
                    _ => P::Unavailable("browser page snapshot unavailable"),
                })?;
            (text, true)
        }
        Err(BrowserFailure::StaleHandle) => return Err(P::PageChanged),
        Err(_) => return Err(P::Unavailable("browser page snapshot unavailable")),
    };
    let embedded_text =
        port.capture_oopif_text(4096, Instant::now() + embedded_frames::OOPIF_CAPTURE_BUDGET);
    let value = port
        .evaluate_in_agent_world(
            Some(before.navigation_id),
            "({title:document.title,selection:window.getSelection()?.toString().slice(0,2048) ?? ''})",
            16_384,
            Instant::now() + Duration::from_secs(5),
        )
        .map_err(|_| P::Unavailable("browser page title unavailable"))?;
    let title = value["title"]
        .as_str()
        .ok_or(P::Unavailable("browser page title unavailable"))?;
    let selection = value["selection"].as_str().unwrap_or("");
    if port.stamp().map_err(|_| P::PageChanged)? != before {
        return Err(P::PageChanged);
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
    let remaining = 4096usize.saturating_sub(text.len());
    let main_text = safe_page_text(&redact_console(&ax_text), remaining, true);
    text.push_str(&embedded_frames::combine_snapshot_text(
        main_text,
        &embedded_text,
        remaining,
    ));
    let url = redact_url(&url);
    if url == "[redacted]" || url.len() > 2048 {
        return Err(P::Unavailable("browser page URL unavailable"));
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
    use crate::devtools::{snapshot::DocumentStamp, transport::Settled};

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
            Ok::<_, PageCaptureError>("https://github.com/org/repo/pull/42".into())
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
            Ok::<_, PageCaptureError>("https://github.com/org/repo".into())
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
            Ok::<_, PageCaptureError>("https://github.com/org/repo".into())
        })
        .err();
        assert_eq!(
            err,
            Some(PageCaptureError::Unavailable(
                "browser page snapshot unavailable"
            ))
        );
    }
}
