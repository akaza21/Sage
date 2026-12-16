//! ChatGPT-parity browser annotation state, pick dispatch, and single-chip Send (`N1`–`N5`, `N8`, `N9`).

use std::time::Duration;

use gpui::{Context, Pixels, Point, Task, Window};
use sage_acp_protocol::intent::ImageMediaType;
use sage_browser::{
    BrowserElement, PickedElement, confirm_element, redacted_element, render_element_prompt,
};
use url::Url;

use crate::state::DRAFT_CHAT_KEY;

use super::BrowserPane;
pub(super) use super::comment_cdp::{CommentDrag, CommentPickResult};
use super::viewport_hygiene::sanitize_url_for_prompt;
use super::worker::WorkerCommand;

pub(super) const MAX_PENDING_ANNOTATIONS: usize = 8;

#[derive(Debug, Clone)]
pub(super) struct PendingAnnotation {
    pub ordinal: u8,
    pub picked: PickedElement,
    pub readable_label: String,
    pub screenshot_png: Option<Vec<u8>>,
    pub css_rect: (f64, f64, f64, f64),
    pub doc_rect: (f64, f64, f64, f64),
    pub backend_node_id: Option<i64>,
    pub in_viewport: bool,
}

#[derive(Default)]
pub(super) struct AnnotationState {
    pub marks: Vec<PendingAnnotation>,
    pub hover_css_rect: Option<(f64, f64, f64, f64)>,
    pub area_capture_armed: bool,
    pub markers_hidden: bool,
    pub capture_notice: Option<String>,
    pub rect_refresh_task: Option<Task<()>>,
    pub bar_offset: (f32, f32),
    pub bar_drag_start: Option<(Point<Pixels>, (f32, f32))>,
}

impl BrowserPane {
    /// Returns `"Ask <harness>"` for the active chat's harness (fallback `"Ask Sage"`), with zero
    /// harness-name branching (`N1`).
    pub(super) fn ask_harness_label(&self, cx: &Context<Self>) -> String {
        let s = self.state.read(cx);
        let key = s.active_chat_id.as_deref().unwrap_or(DRAFT_CHAT_KEY);
        let name = s
            .harness_for_chat(key)
            .or_else(|| s.selected_harness())
            .map(|h| h.name.trim())
            .filter(|n| !n.is_empty());
        match name {
            Some(n) => format!("Ask {n}"),
            None => "Ask Sage".to_owned(),
        }
    }

    pub fn toggle_comment_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        if self.comment_mode {
            self.exit_comment_mode(cx);
        } else {
            self.comment_mode = true;
            self.comment_drag = None;
            self.annotation.hover_css_rect = None;
            self.annotation.area_capture_armed = false;
            self.annotation.markers_hidden = false;
            self.dismiss_pane_popovers(cx);
            if self.is_live() {
                window.focus(&self.preview_focus, cx);
            }
            cx.notify();
        }
    }

    pub fn is_comment_mode_active(&self) -> bool {
        self.comment_mode
    }

    /// Exits annotation mode and clears pending marks and floating bar (`P2-6`).
    pub(super) fn exit_comment_mode(&mut self, cx: &mut Context<Self>) {
        if !self.comment_mode
            && self.comment_drag.is_none()
            && self.annotation.hover_css_rect.is_none()
            && self.annotation.marks.is_empty()
        {
            return;
        }
        self.comment_mode = false;
        self.annotation.area_capture_armed = false;
        self.annotation.markers_hidden = false;
        self.clear_annotations_for_navigation();
        cx.notify();
    }

    /// Clears stale annotation marks on main-frame navigation (`MM3`).
    pub(super) fn clear_annotations_for_navigation(&mut self) {
        self.annotation.marks.clear();
        self.annotation.hover_css_rect = None;
        self.annotation.capture_notice = None;
        self.annotation.rect_refresh_task = None;
        self.annotation.bar_drag_start = None;
        self.comment_drag = None;
    }

    /// Re-reads live viewport rects for all marked elements after scrolling or resizing (`MM1`/`P2-3`)
    /// without ever mutating the user's Hide-markers toggle.
    pub(super) fn schedule_annotation_rect_refresh(&mut self, cx: &mut Context<Self>) {
        self.annotation.hover_css_rect = None;
        if self.annotation.marks.is_empty() || self.worker.is_none() {
            return;
        }
        self.annotation.rect_refresh_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            let _ = this.update(cx, |this, _| {
                this.annotation.rect_refresh_task = None;
                let Some(worker) = &this.worker else { return };
                if this.annotation.marks.is_empty() {
                    return;
                }
                let items = this
                    .annotation
                    .marks
                    .iter()
                    .map(|m| (m.ordinal, m.backend_node_id, m.doc_rect))
                    .collect();
                worker.submit_command(this.nav_seq, WorkerCommand::RefreshAnnotationRects(items));
            });
        }));
    }

    pub(super) fn apply_annotation_rects(
        &mut self,
        rects: Vec<super::warm_start::AnnotationRectResult>,
    ) {
        for (ord, rect) in rects {
            if let Some(mark) = self.annotation.marks.iter_mut().find(|m| m.ordinal == ord) {
                match rect {
                    Some(r) => {
                        mark.css_rect = r;
                        mark.in_viewport = true;
                    }
                    None => mark.in_viewport = false,
                }
            }
        }
    }

    pub(super) fn discard_annotations(&mut self, cx: &mut Context<Self>) {
        self.annotation.area_capture_armed = false;
        self.clear_annotations_for_navigation();
        cx.notify();
    }

    pub(super) fn dispatch_comment_hover(&mut self, x: f64, y: f64) {
        if !self.comment_mode
            || self.annotation.area_capture_armed
            || self.mode.is_artifact_sandbox()
        {
            return;
        }
        let now = std::time::Instant::now();
        if self.last_comment_hover.is_some_and(|(t, lx, ly)| {
            now.duration_since(t).as_millis() < 40 && (lx - x).hypot(ly - y) < 3.0
        }) {
            return;
        }
        self.last_comment_hover = Some((now, x, y));
        if let Some(worker) = &self.worker {
            worker.submit_command(self.nav_seq, WorkerCommand::CommentHover(x, y));
        }
    }

    pub(super) fn dispatch_comment_pick_element(&mut self, x: f64, y: f64, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        let Some(worker) = &self.worker else {
            return;
        };
        let tab_id = self.tab_key();
        worker.submit_command(
            self.nav_seq,
            WorkerCommand::CommentPickElement { x, y, tab_id },
        );
        cx.notify();
    }

    pub(super) fn dispatch_comment_pick_area(&mut self, drag: CommentDrag, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        let Some(worker) = &self.worker else {
            return;
        };
        let (x, y, w, h) = drag.css_rect();
        let tab_id = self.tab_key();
        self.annotation.area_capture_armed = false;
        worker.submit_command(
            self.nav_seq,
            WorkerCommand::CommentPickArea { x, y, w, h, tab_id },
        );
        cx.notify();
    }

    pub(super) fn on_comment_pick_ready(
        &mut self,
        outcome: Result<CommentPickResult, String>,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(pick) => {
                if self.annotation.marks.len() >= MAX_PENDING_ANNOTATIONS {
                    self.toast("Annotation limit reached (max 8 per batch).", true, cx);
                    return;
                }
                let ordinal = (self.annotation.marks.len() + 1) as u8;
                self.annotation.capture_notice = pick.capture_notice;
                self.annotation.marks.push(PendingAnnotation {
                    ordinal,
                    picked: pick.picked,
                    readable_label: pick.readable_label,
                    screenshot_png: pick.screenshot_png,
                    css_rect: pick.css_rect,
                    doc_rect: pick.doc_rect,
                    backend_node_id: pick.backend_node_id,
                    in_viewport: true,
                });
            }
            Err(err) => self.toast(err, true, cx),
        }
        cx.notify();
    }

    /// Bundles all pending annotations into ONE expandable `"N annotation(s)"` composer chip (`N5`).
    pub(super) fn send_pending_annotations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.annotation.marks.is_empty() {
            return;
        }
        let marks = std::mem::take(&mut self.annotation.marks);
        let mut confirmed: Vec<BrowserElement> = Vec::with_capacity(marks.len());
        let mut details: Vec<String> = Vec::with_capacity(marks.len());
        let mut images: Vec<(ImageMediaType, Vec<u8>)> = Vec::new();
        for mark in &marks {
            let Ok(el) = confirm_element(&mark.picked, mark.ordinal, "") else {
                continue;
            };
            if redacted_element(&el).is_err() {
                continue;
            }
            let safe_url = sanitize_url_for_prompt(&el.url);
            let host = Url::parse(&safe_url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_owned))
                .unwrap_or(safe_url);
            details.push(format!(
                "{}. {} ({host})",
                mark.ordinal, mark.readable_label
            ));
            if let Some(bytes) = &mark.screenshot_png {
                images.push((ImageMediaType::Png, bytes.clone()));
            }
            confirmed.push(el);
        }
        if confirmed.is_empty() {
            self.toast("Could not attach annotations.", true, cx);
            return;
        }
        let refs: Vec<&BrowserElement> = confirmed.iter().collect();
        let mut payload = String::new();
        render_element_prompt(&mut payload, &refs);
        let payload = sage_browser::redact_console(payload.trim_start());
        let count = confirmed.len();
        let label = if count == 1 {
            "1 annotation".to_owned()
        } else {
            format!("{count} annotations")
        };
        let chat_key = self
            .state
            .read(cx)
            .active_chat_id
            .clone()
            .unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
        self.state.update(cx, |s, cx| {
            // LL6: the composer chip itself is the feedback; do not emit an extra toast.
            let _ = s.push_rich_context_chip(&chat_key, label, payload, details, images, cx);
            cx.notify();
        });
        self.exit_comment_mode(cx);
        if self.is_live() {
            window.focus(&self.preview_focus, cx);
        }
    }
}
