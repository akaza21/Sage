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
