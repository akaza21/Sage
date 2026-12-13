//! GPUI rendering for editable Chat Artifacts: entry point, artifact list, Preview, and Edit views.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::*, px, relative,
};
use gpui_component::input::Textarea;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::text::TextView;
use gpui_component::{IconName, h_flex, v_flex};

use crate::mermaid::{
    has_mermaid_blocks, render_markdown_with_mermaid, render_mermaid_card, render_svg_card,
    split_mermaid_blocks,
};
use crate::state::{LoadedChat, WorkbenchState};
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

use super::artifact_diff::{render_diff_mode, render_review_drawer};
use super::artifact_editor::{ArtifactComment, ArtifactViewMode, CommentSide};
use super::artifact_toolbar::{
    pill_badge, render_comment_box, render_comment_refs, render_save_bar, render_toolbar,
};
use super::artifacts::{ChatArtifact, collect_artifacts};
use super::{AgentRightPane, empty_state};

pub(super) fn render_artifacts(
    pane: &AgentRightPane,
    loaded: Option<&LoadedChat>,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let artifacts = loaded.map(collect_artifacts).unwrap_or_default();
    let Some(sel) = pane
        .selected_artifact_id
        .as_deref()
        .and_then(|id| artifacts.iter().find(|a| a.id == id))
        .or_else(|| artifacts.first())
    else {
        return empty_state(
            IconName::LayoutDashboard,
            "Plans, diagrams, and markdown artifacts will appear here.",
            p,
        )
        .into_any_element();
    };
    let chat_id = pane.state.read(cx).active_chat_id.as_deref().unwrap_or("");
    let draft = pane.artifact_editor.draft_for(chat_id, &sel.id);
    let original = draft.map(|d| d.original.as_str()).unwrap_or(&sel.markdown);
    let current = draft.map(|d| d.edited.as_str()).unwrap_or(&sel.markdown);
    let comments: &[ArtifactComment] = draft.map(|d| d.comments.as_slice()).unwrap_or(&[]);
    let is_dirty = draft.is_some_and(|d| d.is_dirty());
    let has_feedback = draft.is_some_and(|d| d.has_feedback());

    let list = render_artifact_list(pane, &artifacts, &sel.id, chat_id, p, cx);
    let toolbar = render_toolbar(pane, is_dirty, has_feedback, comments.len(), p, cx);
    let save_bar = pane
        .artifact_editor
        .save_form_open
        .then(|| render_save_bar(pane, p, cx));
    let general_box = (pane.artifact_editor.commenting_target == Some((CommentSide::New, 0)))
        .then(|| render_comment_box(pane, CommentSide::New, 0, p, cx));
    let body = match pane.artifact_editor.mode {
        ArtifactViewMode::Preview => render_preview_mode(pane, sel, current, comments, p, cx),
        ArtifactViewMode::Edit => render_edit_mode(pane, current, is_dirty, comments, p, cx),
        ArtifactViewMode::Diff => {
            render_diff_mode(pane, original, current, is_dirty, comments, p, cx)
        }
    };
    v_flex()
        .flex_1()
        .min_h_0()
        .child(list)
        .child(toolbar)
        .when_some(save_bar, |d, bar| d.child(bar))
        .when_some(general_box, |d, bx| d.child(bx))
        .child(body)
        .into_any_element()
}

fn render_artifact_list(
    pane: &AgentRightPane,
    artifacts: &[ChatArtifact],
    selected_id: &str,
    chat_id: &str,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let mut list = v_flex()
        .id("rp-art-list")
        .max_h(px(124.0))
        .flex_shrink_0()
        .border_b_1()
        .border_color(p.hairline)
        .p(px(6.0))
        .gap(px(2.0))
        .overflow_y_scrollbar();
    for art in artifacts {
        let (is_sel, aid) = (art.id == selected_id, art.id.clone());
        let draft = pane.artifact_editor.draft_for(chat_id, &art.id);
        let (dirty, notes) = (
            draft.is_some_and(|d| d.is_dirty()),
            draft.map_or(0, |d| d.comments.len()),
        );
        list = list.child(
            h_flex()
                .id(SharedString::from(format!("rp-art-{}", art.id)))
                .gap(px(6.0))
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(5.0))
                .items_center()
                .cursor_pointer()
                .when(is_sel, |d| d.bg(p.row_selected))
                .hover(|h| h.bg(p.row_hover))
                .on_click(cx.listener(move |t, _, _, cx| {
                    t.selected_artifact_id = Some(aid.clone());
                    cx.notify();
                }))
                .child(
                    div()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.accent_text)
                        .flex_shrink_0()
                        .child(art.kind),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(p.text_primary)
                        .child(art.title.clone()),
                )
                .when(dirty, |d| {
                    d.child(
                        div()
                            .size(px(6.0))
                            .rounded_full()
                            .bg(p.accent)
                            .flex_shrink_0(),
                    )
                })
                .when(notes > 0, |d| d.child(pill_badge(format!("{notes}"), p))),
        );
    }
    list.into_any_element()
}

fn render_preview_mode(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    current: &str,
    comments: &[ArtifactComment],
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    v_flex()
        .id("rp-artifact-preview")
        .flex_1()
        .min_h_0()
        .p(px(12.0))
        .gap(px(12.0))
        .text_xs()
        .text_color(p.text_primary)
        .overflow_y_scrollbar()
        .child(render_artifact_body(sel, current, pane.state.clone(), p))
        .child(render_review_drawer(pane, current, comments, p, cx))
        .when(!comments.is_empty(), |d| {
            d.child(render_comment_cards(comments, p, cx))
        })
        .into_any_element()
}

fn render_edit_mode(
    pane: &AgentRightPane,
    current: &str,
    is_dirty: bool,
    comments: &[ArtifactComment],
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let (lines, chars) = (current.lines().count().max(1), current.chars().count());
    let status = h_flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .px(px(10.0))
        .py(px(5.0))
        .border_b_1()
        .border_color(p.hairline)
        .child(
            div()
                .text_size(px(11.0))
                .text_color(if is_dirty {
                    p.accent_text
                } else {
                    p.text_muted
                })
                .child(if is_dirty {
                    "Modified from agent output"
                } else {
                    "Unmodified"
                }),
        )
        .child(
            div()
                .text_size(px(11.0))
                .font_family(MONO_FONT_FAMILY)
                .text_color(p.text_dim)
                .child(format!("{lines} lines · {chars} chars")),
        );
    v_flex()
        .flex_1()
        .min_h_0()
        .child(status)
        .child(
            div().flex_1().min_h_0().p(px(10.0)).child(
                Textarea::new(&pane.artifact_editor.editor_input)
                    .h(relative(1.0))
                    .bordered(true)
                    .font_family(MONO_FONT_FAMILY)
                    .text_xs(),
            ),
        )
        .when(!comments.is_empty(), |d| {
            d.child(
                div()
                    .id("rp-art-edit-notes")
                    .max_h(px(120.0))
                    .flex_shrink_0()
                    .px(px(10.0))
                    .pb(px(8.0))
                    .overflow_y_scrollbar()
                    .child(render_comment_cards(comments, p, cx)),
            )
        })
        .into_any_element()
}

fn render_artifact_body(
    sel: &ChatArtifact,
    current: &str,
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    if sel.lang == "mermaid" || sel.lang == "svg" {
        let (card, label) = if sel.lang == "svg" {
            (
                render_svg_card(format!("rp-art-svg-{}", sel.id), current, state, p),
                "SVG source",
            )
        } else {
            (
                render_mermaid_card(format!("rp-art-mmd-{}", sel.id), current, state, p),
                "Mermaid source",
            )
        };
        let src_box = v_flex()
            .w_full()
            .rounded(px(10.0))
            .bg(p.subcard)
            .border_1()
            .border_color(p.hairline)
            .overflow_hidden()
            .child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .border_b_1()
                    .border_color(p.hairline)
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_muted)
                    .child(label),
            )
            .child(
                div()
                    .w_full()
                    .p(px(10.0))
                    .bg(p.card)
                    .font_family(MONO_FONT_FAMILY)
                    .text_xs()
                    .text_color(p.text_secondary)
                    .child(current.trim().to_owned()),
            );
        return v_flex()
            .w_full()
            .gap(px(12.0))
            .child(card)
            .child(src_box)
            .into_any_element();
    }
    let hash = hash_text(current);
    if current.contains("```") || current.contains("<svg") {
        let segs = split_mermaid_blocks(current);
        if has_mermaid_blocks(&segs) {
            return render_markdown_with_mermaid(
                &format!("rp-art-md-{}-{hash}", sel.id),
                segs,
                None,
                (false, false),
                state,
                p,
            );
        }
    }
    TextView::markdown(
        SharedString::from(format!("rp-art-md-{}-{hash}", sel.id)),
        current.to_owned(),
    )
    .selectable(true)
    .into_any_element()
}

fn render_comment_cards(
    comments: &[ArtifactComment],
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let refs: Vec<&ArtifactComment> = comments.iter().collect();
    v_flex()
        .w_full()
        .gap(px(6.0))
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_muted)
                .child(format!("Review notes ({})", comments.len())),
        )
        .child(render_comment_refs(&refs, "card", p, cx))
        .into_any_element()
}

fn hash_text(text: &str) -> u64 {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

impl AgentRightPane {
    pub(super) fn sync_artifact_editor(
        &mut self,
        active: Option<(String, String, String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((chat_id, art_id, markdown, suggested_path)) = active {
            if self
                .artifact_editor
                .active_key
                .as_ref()
                .is_some_and(|(prev_chat, _)| prev_chat != &chat_id)
                && self.selected_artifact_id.as_deref() != Some(art_id.as_str())
            {
                self.selected_artifact_id = None;
            }
            let key = (chat_id.clone(), art_id.clone());
            match self.artifact_editor.ensure_active_draft(
                &chat_id,
                &art_id,
                &markdown,
                suggested_path,
            ) {
                Ok(()) => self.artifact_editor.draft_cap_warned_key = None,
                Err(msg) => {
                    if self.artifact_editor.draft_cap_warned_key.as_ref() != Some(&key) {
                        self.artifact_editor.draft_cap_warned_key = Some(key);
                        self.artifact_toast(msg, true, cx);
                    }
                }
            }
        }
        let ed = &mut self.artifact_editor;
        if let Some(content) = ed.pending_sync_editor.take() {
            ed.suppress_editor_sync = true;
            ed.editor_input
                .update(cx, |ta, cx| ta.set_value(content, window, cx));
            ed.suppress_editor_sync = false;
        }
        if let Some(path) = ed.pending_sync_save_path.take() {
            ed.save_path_input
                .update(cx, |inp, cx| inp.set_value(path, window, cx));
        }
        if std::mem::take(&mut ed.focus_comment_pending) {
            ed.comment_input.update(cx, |inp, cx| inp.focus(window, cx));
        }
        if std::mem::take(&mut ed.focus_save_pending) {
            ed.save_path_input
                .update(cx, |inp, cx| inp.focus(window, cx));
        }
        if std::mem::take(&mut ed.focus_editor_pending) {
            ed.editor_input.update(cx, |ta, cx| ta.focus(window, cx));
        }
    }
}
