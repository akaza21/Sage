//! Artifact-sandbox-only text selection bridge (`PR-06c`).
//!
//! After a pointer release or `Ctrl+C` inside a sandboxed HTML artifact, the worker reads the
//! page's bounded text selection over CDP so the host can copy it to the OS clipboard or open
//! its highlight-to-annotate popover. Standard Browser Preview tabs never issue these commands,
//! and the CDP read returns nothing for them (`sandbox.is_none()`). The read is a local DOM query:
//! it adds no network access, navigation, autofill, or file access to the sandbox.

use std::rc::Rc;

use gpui::{App, Context, KeyDownEvent, Pixels, Point};

use super::BrowserPane;
use super::chromium::{CdpError, ChromiumSession};
use super::warm_start::{SelectionIntent, WorkerCommand};
use crate::ui::copy_and_toast;

/// Longest selection (in chars) the bridge forwards to the clipboard or an annotation quote.
pub const MAX_SANDBOX_SELECTION_CHARS: usize = 4000;

/// Never reads a focused password field; returns the page selection capped in-page.
const READ_SELECTION_JS: &str = "(() => { const a = document.activeElement; \
    if (a && String(a.type || '').toLowerCase() === 'password') return ''; \
    const s = window.getSelection ? String(window.getSelection()) : ''; \
    return s.slice(0, 4000); })()";

/// A finished text selection inside the sandboxed page.
#[derive(Clone, Debug, PartialEq)]
pub struct SandboxSelection {
    pub text: String,
    /// Window position of the pointer release that finished the selection.
    pub anchor: Point<Pixels>,
}

/// Host callback for selection changes (`None` once the page selection is empty).
pub type SandboxSelectionHandler = Rc<dyn Fn(Option<SandboxSelection>, &mut App)>;

/// Normalizes raw page selection text: trims, drops control characters other than newlines and
/// tabs, and caps it at [`MAX_SANDBOX_SELECTION_CHARS`].
pub fn clamp_sandbox_selection(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .take(MAX_SANDBOX_SELECTION_CHARS)
        .collect()
}

impl ChromiumSession {
    pub(super) fn read_sandbox_selection(&mut self) -> Result<String, CdpError> {
        if self.sandbox.is_none() {
            return Ok(String::new());
        }
        let val = self.eval_isolated_or_main(READ_SELECTION_JS)?;
        Ok(clamp_sandbox_selection(val.as_str().unwrap_or_default()))
    }
}

impl BrowserPane {
    /// Routes finished page selections of an artifact sandbox to `handler`. Ignored by standard
    /// Browser Preview tabs.
    pub fn set_sandbox_selection_handler(&mut self, handler: SandboxSelectionHandler) {
        if self.mode.is_artifact_sandbox() {
            self.sandbox_selection = Some(handler);
        }
    }

    pub(super) fn request_sandbox_selection(&mut self, intent: SelectionIntent) {
        if self.mode.is_artifact_sandbox()
            && let Some(worker) = &self.worker
        {
            worker.submit_command(self.nav_seq, WorkerCommand::ReadSelection(intent));
        }
    }

    /// Handles `Ctrl+C` / `Cmd+C` in an artifact sandbox by copying the page selection.
    pub(super) fn intercept_sandbox_copy(&mut self, ev: &KeyDownEvent) -> bool {
        let m = &ev.keystroke.modifiers;
        let primary = if cfg!(target_os = "macos") {
            m.platform && !m.control
        } else {
            m.control && !m.platform
        };
        let copy = primary && !m.alt && !m.shift && ev.keystroke.key.eq_ignore_ascii_case("c");
        if copy && self.mode.is_artifact_sandbox() {
            self.request_sandbox_selection(SelectionIntent::Copy);
        }
        copy && self.mode.is_artifact_sandbox()
    }

    pub(super) fn apply_sandbox_selection(
        &mut self,
        intent: SelectionIntent,
        text: String,
        cx: &mut Context<Self>,
    ) {
        match intent {
            SelectionIntent::Copy if !text.is_empty() => {
                copy_and_toast(&self.state, text, "Copied selection.", cx);
            }
            SelectionIntent::Copy => {}
            SelectionIntent::Annotate(anchor) => {
                if let Some(handler) = self.sandbox_selection.clone() {
                    let sel = (!text.is_empty()).then_some(SandboxSelection { text, anchor });
                    handler(sel, cx);
                }
            }
        }
    }
}
