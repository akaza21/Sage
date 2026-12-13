//! GPUI rendering for Claude Artifacts / ChatGPT Canvas surface:
//! single-row 40px header, scope-isolated Preview with selection-capture seam, Code/Diff views,
//! and clean `ArtifactBodyHooks` integration point for multi-format viewers and voice annotations.

use std::rc::Rc;

use gpui::{
    AnyElement, Context, Div, ElementId, Entity, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, SharedString, Styled, div, prelude::*, px, relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Textarea;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::agent::chat_pane::selectable_md::{
    ActiveSelectionScope, SelectableMarkdown, SelectionCapture, SelectionCaptureCallback,
    SelectionScope, scope_container,
};
use crate::mermaid::{
    MarkdownSegment, has_mermaid_blocks, render_mermaid_card, render_svg_card, split_mermaid_blocks,
};
use crate::state::{LoadedChat, WorkbenchState};
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

use super::artifact_diff::{render_code_comment_gutter, render_comments_drawer, render_diff_mode};
use super::artifact_menus::{HeaderMenuCtx, render_header_menu_overlay, render_save_bar};
use super::artifact_model::{
    ArtifactComment, ArtifactHeaderInput, ArtifactViewMode, CommentSide,
    build_artifact_header_model, hash_artifact_text,
};
use super::artifact_toolbar::{render_artifact_header, render_comment_box};
use super::artifacts::{ChatArtifact, collect_artifacts};
use super::{AgentRightPane, empty_state};

/// Seam payload passed to [`render_artifact_body`] so `w3-integrator` can plug in Lane 1
/// `artifacts.db` records, Lane 2 multi-format viewers (`DiagramCanvas`/`Csv`/`Html`/`Media`),
/// and Lane 4 `SelectionPopover` + Voice `AnnotationComposer` without rewriting layout.
pub(crate) struct ArtifactBodyHooks<'a> {
    pub artifact: &'a ChatArtifact,
    pub content: &'a str,
    pub selection_state: Option<&'a SelectionCapture>,
    pub annotations_state: &'a [ArtifactComment],
}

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

    let header_model = build_artifact_header_model(&ArtifactHeaderInput {
        kind: sel.kind,
        lang: sel.lang,
        title: &sel.title,
        version: pane.artifact_editor.selected_version.unwrap_or(sel.version),
        version_count: sel.version_count,
        artifact_count: artifacts.len(),
        is_dirty,
        staged_annotations: comments.len(),
    });
    let effective_mode =
        if pane.artifact_editor.mode == ArtifactViewMode::Diff && !header_model.show_diff_tab {
            ArtifactViewMode::Preview
        } else {
            pane.artifact_editor.mode
        };

    let header = render_artifact_header(pane, sel, &header_model, is_dirty, p, cx);
    let save_bar = pane
        .artifact_editor
        .save_form_open
        .then(|| render_save_bar(pane, p, cx));
    let selection_box = (pane.artifact_editor.commenting_target == Some((CommentSide::New, 0)))
        .then(|| render_comment_box(pane, CommentSide::New, 0, p, cx));
    let menu_overlay = pane.artifact_editor.open_menu.map(|menu| {
        render_header_menu_overlay(
            pane,
            &HeaderMenuCtx {
                menu,
                artifacts: &artifacts,
                selected: sel,
                current,
                chat_id,
            },
            p,
            cx,
        )
    });
    let body = match effective_mode {
        ArtifactViewMode::Preview => render_preview_mode(pane, sel, current, comments, p, cx),
        ArtifactViewMode::Code => render_code_mode(pane, current, is_dirty, comments, p, cx),
        ArtifactViewMode::Diff => {
            render_diff_mode(pane, original, current, is_dirty, comments, p, cx)
        }
    };
    let comments_drawer = pane
        .artifact_editor
        .comments_open
        .then(|| render_comments_drawer(comments, p, cx));

    let body_stack = v_flex()
        .flex_1()
        .min_h_0()
        .relative()
        .child(body)
        .when_some(comments_drawer, |d, drawer| d.child(drawer))
        .when_some(menu_overlay, |d, menu| d.child(menu));
    v_flex()
        .flex_1()
        .min_h_0()
        .child(header)
        .when_some(save_bar, |d, bar| d.child(bar))
        .when_some(selection_box, |d, bx| d.child(bx))
        .child(body_stack)
        .into_any_element()
}

fn render_preview_mode(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    current: &str,
    comments: &[ArtifactComment],
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let entity = cx.entity().downgrade();
    let on_selection: SelectionCaptureCallback = Rc::new(move |capture, _, cx| {
        let _ = entity.update(cx, |this, cx| {
            this.artifact_editor.active_selection = capture;
            cx.notify();
        });
    });
    let hooks = ArtifactBodyHooks {
        artifact: sel,
        content: current,
        selection_state: pane.artifact_editor.active_selection.as_ref(),
        annotations_state: comments,
    };
    let popover = hooks
        .selection_state
        .filter(|cap| cap.scope == SelectionScope::ArtifactPane && !cap.selected_text.is_empty())
        .map(|cap| render_selection_popover_slot(cap, p, cx));
    let scroller = v_flex()
        .id("rp-artifact-preview")
        .size_full()
        .p(px(14.0))
        .gap(px(12.0))
        .text_size(px(13.5))
        .line_height(px(22.0))
        .text_color(p.text_primary)
        .overflow_y_scrollbar()
        .child(render_artifact_body(
            &hooks,
            pane.state.clone(),
            on_selection.clone(),
            p,
        ));
    let scoped = scope_container(
        "rp-artifact-preview-scope",
        SelectionScope::ArtifactPane,
        Some(on_selection),
    )
    .size_full()
    .child(scroller);
    div()
        .flex_1()
        .min_h_0()
        .relative()
        .child(scoped)
        .when_some(popover, |d, pop| d.child(pop))
        .into_any_element()
}

/// Renders the core artifact body using scope-isolated Markdown and diagram cards.
///
/// Integration seam for `w3-integrator`: dispatch on `hooks.artifact.lang` here to plug in
/// Lane 2's `DiagramCanvas`, `Csv`, `Html`, and `Media` viewers.
pub(crate) fn render_artifact_body(
    hooks: &ArtifactBodyHooks<'_>,
    state: Entity<WorkbenchState>,
    on_selection: SelectionCaptureCallback,
    p: &SagePalette,
) -> AnyElement {
    let (sel, current) = (hooks.artifact, hooks.content);
    let _annotation_count = hooks.annotations_state.len();
    let content_el = if sel.lang == "svg" {
        render_svg_card(format!("rp-art-svg-{}", sel.id), current, state, p)
    } else if sel.lang == "mermaid" {
        render_mermaid_card(format!("rp-art-mmd-{}", sel.id), current, state, p)
    } else {
        let hash = hash_artifact_text(current);
        let segs = (current.contains("```") || current.contains("<svg"))
            .then(|| split_mermaid_blocks(current))
            .filter(|s| has_mermaid_blocks(s));
        if let Some(segs) = segs {
            let mut body = v_flex().w_full().gap(px(10.0));
            for (idx, seg) in segs.into_iter().enumerate() {
                let id = format!("rp-art-md-{}-{hash}", sel.id);
                let child = match seg {
                    MarkdownSegment::Prose(md) => SelectableMarkdown::new(
                        SharedString::from(format!("{id}-p{idx}")),
                        md,
                        SelectionScope::ArtifactPane,
                    )
                    .on_selection_change(on_selection.clone())
                    .into_any_element(),
                    MarkdownSegment::Mermaid(src) => {
                        render_mermaid_card(format!("{id}-m{idx}"), &src, state.clone(), p)
                    }
                    MarkdownSegment::Svg(src) => {
                        render_svg_card(format!("{id}-s{idx}"), &src, state.clone(), p)
                    }
                };
                body = body.child(child);
            }
            body.into_any_element()
        } else {
            SelectableMarkdown::new(
                SharedString::from(format!("rp-art-md-{}-{hash}", sel.id)),
                current.to_owned(),
                SelectionScope::ArtifactPane,
            )
            .on_selection_change(on_selection)
            .into_any_element()
        }
    };
    let Some(summary) = sel.summary.as_deref().filter(|s| !s.trim().is_empty()) else {
        return content_el;
    };
    v_flex()
        .w_full()
        .gap(px(10.0))
        .child(
            div()
                .pb(px(6.0))
                .border_b_1()
                .border_color(p.hairline)
                .text_xs()
                .text_color(p.text_muted)
                .child(summary.to_owned()),
        )
        .child(content_el)
        .into_any_element()
}

/// Lightweight highlight-to-annotate floating popover seam anchored over Preview selections.
///
/// `w3-integrator` can upgrade this slot to Lane 4's full `SelectionPopover` (`Comment` with
/// Voice Mic / `Ask Sage` / `Copy`).
fn render_selection_popover_slot(
    capture: &SelectionCapture,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let (quote_comment, quote_copy) =
        (capture.selected_text.clone(), capture.selected_text.clone());
    let comment_btn = Button::new("rp-art-sel-comment")
        .xsmall()
        .primary()
        .icon(AssetIcon::MessageSquare)
        .label("Comment")
        .on_click(cx.listener(move |t, _, _, cx| {
            ActiveSelectionScope::clear_scope(SelectionScope::ArtifactPane, cx);
            t.start_selection_comment(quote_comment.clone(), cx);
        }));
    let copy_btn = Button::new("rp-art-sel-copy")
        .xsmall()
        .ghost()
        .icon(IconName::Copy)
        .label("Copy")
        .on_click(cx.listener(move |t, _, _, cx| {
            t.artifact_editor.active_selection = None;
            t.copy_text_with_toast(quote_copy.clone(), "Copied selection.", cx);
        }));
    let dismiss_btn = Button::new("rp-art-sel-dismiss")
        .xsmall()
        .ghost()
        .compact()
        .icon(IconName::Close)
        .tooltip("Dismiss")
        .on_click(cx.listener(|t, _, _, cx| {
            t.artifact_editor.active_selection = None;
            ActiveSelectionScope::clear_scope(SelectionScope::ArtifactPane, cx);
            cx.notify();
        }));
    let pill = h_flex()
        .gap(px(4.0))
        .p(px(4.0))
        .rounded(px(9.0))
        .bg(p.popover)
        .border_1()
        .border_color(p.hairline_strong)
        .shadow_lg()
        .items_center()
        .child(comment_btn)
        .child(copy_btn)
        .child(dismiss_btn);
    div()
        .id("rp-art-selection-popover")
        .absolute()
        .bottom(px(12.0))
        .right(px(14.0))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(pill)
        .into_any_element()
}

fn render_code_mode(
    pane: &AgentRightPane,
    current: &str,
    is_dirty: bool,
    comments: &[ArtifactComment],
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let (lines, chars) = (current.lines().count().max(1), current.chars().count());
    let gutter_open = pane.artifact_editor.code_gutter_open;
    let state_lbl = div()
        .text_size(px(11.0))
        .text_color(if is_dirty {
            p.accent_text
        } else {
            p.text_muted
        })
        .child(if is_dirty { "Modified" } else { "Source" });
    let toggle_btn = Button::new("rp-art-code-gutter-toggle")
        .xsmall()
        .ghost()
        .icon(AssetIcon::MessageSquare)
        .label(if gutter_open {
            "Edit source"
        } else {
            "Line comments"
        })
        .on_click(cx.listener(|t, _, _, cx| {
            t.artifact_editor.code_gutter_open = !t.artifact_editor.code_gutter_open;
            cx.notify();
        }));
    let stats = div()
        .text_size(px(11.0))
        .font_family(MONO_FONT_FAMILY)
        .text_color(p.text_dim)
        .child(format!("{lines} lines · {chars} chars"));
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
            h_flex()
                .gap(px(8.0))
                .items_center()
                .child(state_lbl)
                .child(toggle_btn),
        )
        .child(stats);
    let body = if gutter_open {
        render_code_comment_gutter(pane, current, comments, p, cx)
    } else {
        let ta = Textarea::new(&pane.artifact_editor.editor_input)
            .h(relative(1.0))
            .bordered(true)
            .font_family(MONO_FONT_FAMILY)
            .text_xs();
        div()
            .flex_1()
            .min_h_0()
            .p(px(10.0))
            .child(ta)
            .into_any_element()
    };
    v_flex()
        .flex_1()
        .min_h_0()
        .child(status)
        .child(body)
        .into_any_element()
}

pub(super) fn pill_badge(label: String, p: &SagePalette) -> Div {
    div()
        .px(px(5.0))
        .py(px(1.0))
        .rounded(px(4.0))
        .bg(p.accent_surface)
        .text_size(px(10.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.accent_text)
        .flex_shrink_0()
        .child(label)
}

pub(super) fn ghost_icon_btn(
    id: impl Into<ElementId>,
    icon: IconName,
    tip: &'static str,
) -> Button {
    Button::new(id)
        .xsmall()
        .ghost()
        .compact()
        .icon(icon)
        .tooltip(tip)
}
