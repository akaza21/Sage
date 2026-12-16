//! Comment-on-page mode (`BP-9`): click element or drag area -> anchored comment card ->
//! redacted, JSON-quoted `ComposerContextChip` (+ optional clipped PNG) routed through
//! `sage_browser::{pick_element, confirm_element, redacted_element, render_element_prompt, admit_screenshot}`.

use std::sync::Arc;

use gpui::{
    AnyElement, Context, Image, ImageFormat, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex};
use sage_acp_protocol::intent::ImageMediaType;
use sage_browser::{
    PageElement, PickedElement, confirm_element, pick_element, redacted_element,
    render_element_prompt,
};
use url::Url;

use crate::popover::popover_surface;
use crate::state::{ComposerAttachment, DRAFT_CHAT_KEY};
use crate::theme::SagePalette;

use super::BrowserPane;
pub(super) use super::comment_cdp::{CommentDrag, CommentPickResult};
use super::viewport_hygiene::sanitize_url_for_prompt;
use super::worker::WorkerCommand;

/// Validates, redacts, and formats a picked page element or area with a user comment into a
/// `(chip_label, chip_payload)` pair using `sage_browser`'s canonical element prompt renderer.
pub fn build_comment_chip_payload(
    page: &PageElement,
    role: &str,
    name: &str,
    tab_id: &str,
    url: &str,
    ordinal: u8,
    comment: &str,
) -> Result<(String, String), String> {
    let mut sanitized = page.clone();
    if sanitized.sensitive || sanitized.controls {
        sanitized.text.clear();
    }
    let picked = pick_element(&sanitized, role, name, tab_id, url).map_err(|e| e.to_string())?;
    build_confirmed_comment_chip(&picked, ordinal, comment)
}

pub(super) fn build_confirmed_comment_chip(
    picked: &PickedElement,
    ordinal: u8,
    comment: &str,
) -> Result<(String, String), String> {
    let el = confirm_element(picked, ordinal, comment.trim()).map_err(|e| e.to_string())?;
    redacted_element(&el).map_err(|e| e.to_string())?;
    let safe_url = sanitize_url_for_prompt(&el.url);
    let host = Url::parse(&safe_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or(safe_url);
    let label = format!("Element {ordinal}: {} @ {host}", el.selector);
    let mut payload = String::new();
    render_element_prompt(&mut payload, &[&el]);
    Ok((label, payload.trim_start().to_owned()))
}

impl BrowserPane {
    pub fn toggle_comment_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        if self.comment_mode {
            self.exit_comment_mode(cx);
        } else {
            self.comment_mode = true;
            self.comment_drag = None;
            self.comment_target = None;
            self.menu_open = false;
            self.autofill_open = false;
            self.downloads_open = false;
            if let Some(worker) = &self.worker {
                worker.submit_command(self.nav_seq, WorkerCommand::SetCommentMode(true));
            }
            if self.is_live() {
                window.focus(&self.preview_focus, cx);
            }
            cx.notify();
        }
    }

    pub fn is_comment_mode_active(&self) -> bool {
        self.comment_mode
    }

    pub(super) fn exit_comment_mode(&mut self, cx: &mut Context<Self>) {
        if !self.comment_mode && self.comment_target.is_none() && self.comment_drag.is_none() {
            return;
        }
        self.comment_mode = false;
        self.comment_drag = None;
        self.comment_target = None;
        if let Some(worker) = &self.worker {
            worker.submit_command(self.nav_seq, WorkerCommand::SetCommentMode(false));
        }
        cx.notify();
    }

    pub(super) fn dispatch_comment_hover(&mut self, x: f64, y: f64) {
        if !self.comment_mode || self.comment_target.is_some() || self.mode.is_artifact_sandbox() {
            return;
        }
        let now = std::time::Instant::now();
        if self.last_comment_hover.is_some_and(|(t, lx, ly)| {
            now.duration_since(t).as_millis() < 50 && (lx - x).hypot(ly - y) < 4.0
        }) {
            return;
        }
        self.last_comment_hover = Some((now, x, y));
        if let Some(worker) = &self.worker {
            worker.submit_command(self.nav_seq, WorkerCommand::CommentHover(x, y));
        }
    }

    pub(super) fn dispatch_comment_pick_element(
        &mut self,
        x: f64,
        y: f64,
        anchor_local: (f32, f32),
        cx: &mut Context<Self>,
    ) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        let Some(worker) = &self.worker else {
            return;
        };
        let tab_id = self.tab_key();
        worker.submit_command(
            self.nav_seq,
            WorkerCommand::CommentPickElement {
                x,
                y,
                anchor_local,
                tab_id,
            },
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
        let (lx, ly, lw, lh) = drag.local_rect();
        let tab_id = self.tab_key();
        worker.submit_command(
            self.nav_seq,
            WorkerCommand::CommentPickArea {
                x,
                y,
                w,
                h,
                anchor_local: (lx + lw, ly + lh),
                tab_id,
            },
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
                self.comment_target = Some(pick);
                self.pending_comment_focus = true;
            }
            Err(err) => self.toast(err, true, cx),
        }
        cx.notify();
    }

    pub(super) fn cancel_comment_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.comment_target = None;
        self.pending_comment_focus = false;
        self.comment_input
            .update(cx, |inp, cx| inp.set_value("", window, cx));
        if self.is_live() {
            window.focus(&self.preview_focus, cx);
        }
        cx.notify();
    }

    pub(super) fn submit_comment_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.comment_target.take() else {
            return;
        };
        let comment = self.comment_input.read(cx).value().to_string();
        self.comment_input
            .update(cx, |inp, cx| inp.set_value("", window, cx));
        let ordinal = self.comment_ordinal.clamp(1, 8);
        let (label, payload) = match build_confirmed_comment_chip(&target.picked, ordinal, &comment)
        {
            Ok(pair) => pair,
            Err(err) => {
                self.toast(format!("Could not attach page comment: {err}"), true, cx);
                return;
            }
        };
        self.comment_ordinal = if ordinal >= 8 { 1 } else { ordinal + 1 };
        let chat_key = self
            .state
            .read(cx)
            .active_chat_id
            .clone()
            .unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
        let png = target.screenshot_png;
        let sel = target.picked.selector.clone();
        self.state.update(cx, |s, cx| {
            let added = s.push_context_chip(&chat_key, label, payload, cx);
            if added {
                if let Some(bytes) = png {
                    let preview = Arc::new(Image::from_bytes(ImageFormat::Png, bytes.clone()));
                    let byte_len = bytes.len();
                    let _ = s.push_attachment(
                        &chat_key,
                        ComposerAttachment {
                            id: format!("browser-clip-{}", uuid::Uuid::new_v4().simple()),
                            label: format!("Element {ordinal} clip.png"),
                            kind: "image".to_owned(),
                            content: String::new(),
                            byte_len,
                            image_media_type: Some(ImageMediaType::Png),
                            image_bytes: Some(bytes),
                            image_preview: Some(preview),
                        },
                        cx,
                    );
                }
                s.push_toast(format!("Comment attached to chat: {sel}"), false);
            }
            cx.notify();
        });
        self.exit_comment_mode(cx);
        if self.is_live() {
            window.focus(&self.preview_focus, cx);
        }
    }
}

pub(super) fn render_comment_drag_rect(drag: CommentDrag, p: SagePalette) -> AnyElement {
    let (x, y, w, h) = drag.local_rect();
    div()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(w.max(1.0)))
        .h(px(h.max(1.0)))
        .rounded(px(4.0))
        .bg(p.accent_surface.opacity(0.35))
        .border_1()
        .border_color(p.accent)
        .into_any_element()
}

pub(super) fn render_comment_card(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> Option<AnyElement> {
    let target = pane.comment_target.as_ref()?;
    let (ax, ay) = target.anchor_local;
    let (max_w, max_h) = pane.frame_bounds.get().map_or((640.0, 400.0), |b| {
        (f32::from(b.size.width), f32::from(b.size.height))
    });
    let card_w = 296.0_f32;
    let card_h = 112.0_f32;
    let left = ax.clamp(8.0, (max_w - card_w - 8.0).max(8.0));
    let top = (ay + 8.0).clamp(8.0, (max_h - card_h - 8.0).max(8.0));
    let header = if target.is_area {
        format!(
            "Area {}×{}",
            target.picked.bounds.width, target.picked.bounds.height
        )
    } else {
        target.picked.selector.clone()
    };

    Some(
        div()
            .id("browser-comment-card")
            .debug_selector(|| "browser-comment-card".into())
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(card_w))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                popover_surface(&p)
                    .w_full()
                    .p(px(10.0))
                    .gap(px(8.0))
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        Icon::new(IconName::Inspector)
                                            .size(px(12.0))
                                            .text_color(p.accent),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(11.5))
                                            .font_medium()
                                            .text_color(p.text_primary)
                                            .child(header),
                                    ),
                            )
                            .child(
                                div()
                                    .id("browser-comment-cancel")
                                    .px(px(4.0))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .cursor_pointer()
                                    .hover(|h| h.bg(p.row_hover))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel_comment_card(window, cx);
                                    }))
                                    .child(
                                        Icon::new(IconName::Close)
                                            .size(px(12.0))
                                            .text_color(p.text_muted),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .rounded(px(6.0))
                            .bg(p.composer)
                            .border_1()
                            .border_color(p.hairline_strong)
                            .px(px(6.0))
                            .py(px(2.0))
                            .child(
                                Input::new(&pane.comment_input)
                                    .small()
                                    .appearance(false)
                                    .bordered(false),
                            ),
                    )
                    .child(
                        h_flex().justify_end().gap(px(6.0)).child(
                            div()
                                .id("browser-comment-submit")
                                .px(px(10.0))
                                .py(px(4.0))
                                .rounded(px(6.0))
                                .bg(p.accent)
                                .text_size(px(11.5))
                                .font_medium()
                                .text_color(p.text_inverse)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.submit_comment_card(window, cx);
                                }))
                                .child("Attach to chat"),
                        ),
                    ),
            )
            .into_any_element(),
    )
}
