//! Artifact-sandbox-only text selection & persistent annotation mark bridge (`PR-06c`, `VQ1`).
//!
//! After a pointer release or `Ctrl+C` inside a sandboxed HTML artifact, the worker reads the
//! page's bounded text selection (preserving raw `\n`/`\t` for copy while deriving the walked DOM
//! quote and occurrence for mark anchoring) and any clicked mark ID over CDP. Standard Browser
//! Preview tabs never issue these commands, and all CDP calls return early when `sandbox.is_none()`.
//! Both reads and mark syncs execute strictly inside Chromium's isolated world (`eval_in_isolated_world`,
//! fail-closed with zero fallback to the page main world) and add no network access, navigation,
//! autofill, or file access to the sandbox.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{App, Context, KeyDownEvent, Pixels, Point};
use serde_json::{Value, json};

use super::BrowserPane;
use super::actions::is_primary_chord;
use super::chromium::{CdpError, ChromiumSession, FrameSnapshot};
pub use super::viewport_hygiene::SandboxAnnotationMark;
use super::viewport_hygiene::{HOVER_MOVE_INTERVAL_MS, HoverMoveDecision, decide_hover_move};
use super::warm_start::WorkerCommand;
use crate::ui::copy_and_toast;

/// Longest selection (in chars) the bridge forwards to the clipboard or an annotation quote.
pub const MAX_SANDBOX_SELECTION_CHARS: usize = 4000;
/// Maximum persisted annotation marks synced into one sandboxed HTML document.
pub const MAX_SANDBOX_MARKS: usize = 64;

/// Why the host asked for the page selection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum SelectionIntent {
    /// `Ctrl+C` / `Cmd+C`: copy the selection to the OS clipboard.
    Copy,
    /// Pointer release at this window position: offer the annotate popover there.
    Annotate { anchor: Point<Pixels>, press: u64 },
}

const WALK_TEXT_JS: &str = include_str!("sandbox_walk.js");
const READ_SELECTION_JS: &str = include_str!("sandbox_read_selection.js");
const SYNC_MARKS_BODY_JS: &str = include_str!("sandbox_sync_marks.js");

/// A finished text selection or persisted mark click inside a sandboxed HTML artifact.
#[derive(Clone, Debug, PartialEq)]
pub struct SandboxSelection {
    /// Raw browser selection text preserving line breaks (`\n`) and tabs (`\t`) for Copy / Ask Sage.
    pub text: String,
    /// Walked visible DOM quote matching the mark painter's normalization (handles `<br>` & `text-transform`).
    pub quote: String,
    /// Window position of the pointer release that finished the selection.
    pub anchor: Point<Pixels>,
    /// Zero-based occurrence index of `quote` in normalized document text.
    pub occurrence: usize,
    /// Set when the pointer release was a click on a persisted `<mark data-sage-mark-id>`.
    pub clicked_mark_id: Option<String>,
}

/// Host callback for selection changes or clicked marks (`None` once the page selection is empty).
pub type SandboxSelectionHandler = Rc<dyn Fn(Option<SandboxSelection>, &mut App)>;

/// Parsed JSON bridge payload returned by `sandbox_read_selection.js`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ParsedSandboxSelection {
    /// Raw browser selection preserving `\n` and `\t` for clipboard Copy.
    pub text: String,
    /// Walked DOM quote used for occurrence-aware mark anchoring.
    pub quote: String,
    pub occurrence: usize,
    pub clicked_mark_id: Option<String>,
}

/// Normalizes raw page selection text: trims, drops control characters other than newlines and
/// tabs, and caps it at [`MAX_SANDBOX_SELECTION_CHARS`].
pub fn clamp_sandbox_selection(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .take(MAX_SANDBOX_SELECTION_CHARS)
        .collect()
}

/// Encodes annotation marks as escaped JSON safe for embedding in JS or `<script>` contexts.
pub fn encode_sandbox_marks_json(marks: &[SandboxAnnotationMark]) -> String {
    let arr: Vec<Value> = marks
        .iter()
        .take(MAX_SANDBOX_MARKS)
        .map(|m| json!({"id": m.id, "quote": m.quote, "comment": m.comment, "meta": m.meta, "occurrence": m.occurrence}))
        .collect();
    Value::Array(arr)
        .to_string()
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

/// Parses the JSON bridge output from `sandbox_read_selection.js` (falling back to plain clamped text).
pub fn parse_sandbox_selection_payload(raw: &str) -> ParsedSandboxSelection {
    let trimmed = raw.trim();
    let Ok(Value::Object(o)) = serde_json::from_str::<Value>(trimmed) else {
        let clamped = clamp_sandbox_selection(trimmed);
        return ParsedSandboxSelection {
            quote: clamped.clone(),
            text: clamped,
            ..Default::default()
        };
    };
    let s = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or("");
    let text = clamp_sandbox_selection(s("text"));
    let quote_raw = clamp_sandbox_selection(s("quote"));
    let quote = if quote_raw.is_empty() {
        text.clone()
    } else {
        quote_raw
    };
    let mark: String = s("clicked_mark_id").trim().chars().take(128).collect();
    ParsedSandboxSelection {
        text,
        quote,
        occurrence: o.get("occurrence").and_then(Value::as_u64).unwrap_or(0) as usize,
        clicked_mark_id: (!mark.is_empty()).then_some(mark),
    }
}

impl ChromiumSession {
    pub(super) fn read_sandbox_selection(&mut self) -> Result<String, CdpError> {
        if self.sandbox.is_none() {
            return Ok(String::new());
        }
        let js = READ_SELECTION_JS.replace("__WALK__", WALK_TEXT_JS);
        Ok(self
            .eval_in_isolated_world(&js, false)?
            .as_str()
            .unwrap_or_default()
            .to_owned())
    }

    pub(super) fn sync_sandbox_marks(
        &mut self,
        marks: &[SandboxAnnotationMark],
    ) -> Result<Option<FrameSnapshot>, CdpError> {
        if self.sandbox.is_none() {
            return Ok(None);
        }
        let js = SYNC_MARKS_BODY_JS
            .replace("__MARKS_JSON__", &encode_sandbox_marks_json(marks))
            .replace("__WALK__", WALK_TEXT_JS);
        let _ = self.eval_in_isolated_world(&js, false)?;
        self.capture_frame().map(Some)
    }
}

impl BrowserPane {
    fn hover_blocked(&self) -> bool {
        self.comment_mode || self.pointer_selecting || self.menu_open || self.autofill_open
    }

    fn send_hover_point(&mut self, pos: Option<(f64, f64)>) {
        let (x, y) = pos.unwrap_or((-1.0, -1.0));
        self.last_pointer_move = pos.map(|_| Instant::now());
        self.send_worker(WorkerCommand::Pointer {
            kind: "mouseMoved",
            x,
            y,
            click_count: 0,
            capture: false,
        });
    }

    /// Forwards throttled (`36 ms`) hover `mouseMoved` (`buttons: 0`) events to CDP and schedules
    /// one bounded trailing flush if the pointer stops inside the throttle window.
    pub(super) fn dispatch_hover(&mut self, pos: Option<(f64, f64)>, cx: &mut Context<Self>) {
        let elapsed = pos.and_then(|_| self.last_pointer_move.map(|t| t.elapsed().as_millis()));
        match decide_hover_move(
            self.visible,
            self.frozen,
            self.worker.is_some(),
            self.hover_blocked(),
            elapsed,
        ) {
            HoverMoveDecision::Ignore => {
                (self.hover_trailing, self.hover_flush_task) = (None, None)
            }
            HoverMoveDecision::SendNow => {
                (self.hover_trailing, self.hover_flush_task) = (None, None);
                self.send_hover_point(pos);
            }
            HoverMoveDecision::DeferTrailing => {
                self.hover_trailing = pos;
                if self.hover_flush_task.is_some() {
                    return;
                }
                let wait = HOVER_MOVE_INTERVAL_MS
                    .saturating_sub(elapsed.unwrap_or(0))
                    .max(1) as u64;
                self.hover_flush_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(wait))
                        .await;
                    let _ = this.update(cx, |p, _| {
                        p.hover_flush_task = None;
                        if let Some(pt) = p.hover_trailing.take()
                            && p.visible
                            && !p.frozen
                            && p.worker.is_some()
                            && !p.hover_blocked()
                        {
                            p.send_hover_point(Some(pt));
                        }
                    });
                }));
            }
        }
    }

    /// Routes finished page selections and mark clicks of an artifact sandbox to `handler`.
    /// Ignored by standard Browser Preview tabs.
    pub fn set_sandbox_selection_handler(&mut self, handler: SandboxSelectionHandler) {
        if self.mode.is_artifact_sandbox() {
            self.sandbox_selection = Some(handler);
        }
    }

    /// Syncs persisted annotation marks live into an artifact sandbox DOM without reloading.
    /// Ignored by standard Browser Preview tabs.
    pub fn sync_sandbox_marks(&mut self, marks: Vec<SandboxAnnotationMark>) {
        if self.mode.is_artifact_sandbox() {
            self.send_worker(WorkerCommand::SyncSandboxMarks(marks));
        }
    }

    pub(super) fn request_sandbox_selection(&mut self, intent: SelectionIntent) {
        if self.mode.is_artifact_sandbox() {
            self.send_worker(WorkerCommand::ReadSelection(intent));
        }
    }

    /// Handles `Ctrl+C` / `Cmd+C` in an artifact sandbox by copying the raw page selection
    /// (preserving `\n` line breaks and `\t` table tabs).
    pub(super) fn intercept_sandbox_copy(&mut self, ev: &KeyDownEvent) -> bool {
        let copy = self.mode.is_artifact_sandbox() && is_primary_chord(ev, "c");
        if copy {
            self.request_sandbox_selection(SelectionIntent::Copy);
        }
        copy
    }

    pub(super) fn apply_sandbox_selection(
        &mut self,
        intent: SelectionIntent,
        raw: String,
        cx: &mut Context<Self>,
    ) {
        let p = parse_sandbox_selection_payload(&raw);
        match intent {
            SelectionIntent::Copy if !p.text.is_empty() => {
                copy_and_toast(&self.state, p.text, "Copied selection.", cx);
            }
            SelectionIntent::Copy => {}
            SelectionIntent::Annotate { press, .. } if press != self.pointer_presses => {}
            SelectionIntent::Annotate { anchor, .. } => {
                if let Some(handler) = self.sandbox_selection.clone() {
                    let sel =
                        (!p.text.is_empty() || !p.quote.is_empty() || p.clicked_mark_id.is_some())
                            .then_some(SandboxSelection {
                                text: p.text,
                                quote: p.quote,
                                anchor,
                                occurrence: p.occurrence,
                                clicked_mark_id: p.clicked_mark_id,
                            });
                    handler(sel, cx);
                }
            }
        }
    }
}
