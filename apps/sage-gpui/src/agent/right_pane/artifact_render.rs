//! GPUI rendering for Claude Artifacts / ChatGPT Canvas surface:
//! single-row 40px header, scope-isolated Preview with multi-format viewer dispatch,
//! edge-to-edge live HTML sandbox, highlight-to-annotate popover (Markdown text and HTML sandbox
//! selections) + voice composer, Comments panel, and Code/Diff views.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, Styled, div,
    prelude::*, px, relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Textarea;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::agent::chat_pane::annotations::{
    SELECT_TEXT_COMMENT_HINT, clamp_comment_popover, comment_popover_width,
};
use crate::agent::chat_pane::selectable_md::{
    SelectionCaptureCallback, SelectionScope, scope_container,
};
use crate::mermaid::viewers::{ArtifactViewerKind, HtmlThumbKey, render_html_preview};
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

use super::artifact_body::{
    ArtifactBodyHooks, render_artifact_body, render_reference_button, render_save_bar,
    resolve_viewer_kind,
};
use super::artifact_comments::render_comment_box;
use super::artifact_diff::{render_code_comment_gutter, render_comments_drawer, render_diff_mode};
use super::artifact_explorer::render_artifact_explorer;
use super::artifact_list::render_artifact_list;
use super::artifact_menus::{HeaderMenuCtx, render_header_menu_overlay};
use super::artifact_model::{
    ArtifactComment, ArtifactHeaderInput, ArtifactOrigin, ArtifactViewMode, CommentSide,
    build_artifact_header_model, hash_artifact_text, is_media,
};
use super::artifact_sync::{HtmlLiveTarget, sync_html_live};
use super::artifact_toolbar::{
    HeaderTier, artifact_pane_width, header_tier, pane_bounds_tracker, render_artifact_header,
};
use super::artifacts::ChatArtifact;
use super::{AgentRightPane, empty_state};

pub(super) fn render_artifacts(
    pane: &mut AgentRightPane,
    p: &SagePalette,
    window: &mut gpui::Window,
    cx: &mut Context<AgentRightPane>,
) -> AnyElement {
    pane.artifact_explorer.flush_pending_clear(window, cx);
    let artifacts = pane.resolved_artifacts(pane.state.read(cx));
    if artifacts.is_empty() {
        pane.drop_html_live_capturing_thumb(cx);
        return empty_state(
            IconName::LayoutDashboard,
            "Plans, diagrams, documents, and media artifacts will appear here.",
            p,
        )
        .into_any_element();
    }
    let previewable_sel = pane
        .selected_artifact_id
        .as_deref()
        .and_then(|id| {
            artifacts
                .iter()
                .find(|a| a.id == id && !matches!(a.origin, ArtifactOrigin::WorkspaceFile { .. }))
        })
        .or_else(|| {
            artifacts
                .iter()
                .find(|a| !matches!(a.origin, ArtifactOrigin::WorkspaceFile { .. }))
        });
    let (Some(sel), false) = (previewable_sel, pane.artifact_explorer.open) else {
        pane.drop_html_live_capturing_thumb(cx);
        return render_artifact_explorer(pane, &artifacts, previewable_sel.is_some(), p, cx);
    };
    let chat_id = pane
        .state
        .read(cx)
        .active_chat_id
        .clone()
        .unwrap_or_default();
    let draft = pane.artifact_editor.draft_for(&chat_id, &sel.id);
    let original = draft.map(|d| d.original.as_str()).unwrap_or(&sel.markdown);
    let current = draft.map(|d| d.edited.as_str()).unwrap_or(&sel.markdown);
    let comments: &[ArtifactComment] = draft.map(|d| d.comments.as_slice()).unwrap_or(&[]);
    let is_dirty = draft.is_some_and(|d| d.is_dirty());
    let active_version = pane.artifact_editor.selected_version.unwrap_or(sel.version);
    let staged_annotations = comments.len() + pane.artifact_annotations.open_count_for(&sel.id);

    let header_model = build_artifact_header_model(&ArtifactHeaderInput {
        kind: sel.kind,
        lang: sel.lang.as_str(),
        title: &sel.title,
        version: active_version,
        version_count: sel.version_count,
        is_dirty,
        staged_annotations,
    });
    let effective_mode =
        if pane.artifact_editor.mode == ArtifactViewMode::Diff && !header_model.show_diff_tab {
            ArtifactViewMode::Preview
        } else {
            pane.artifact_editor.mode
        };
    let viewer_kind = resolve_viewer_kind(sel.kind, &sel.lang);
    let is_html = viewer_kind == ArtifactViewerKind::Html;
    let pinned_version = pane.artifact_editor.selected_version.is_some();
    let html_target = (is_html && effective_mode == ArtifactViewMode::Preview).then(|| {
        let mut h = DefaultHasher::new();
        (&chat_id, &sel.id, active_version, current).hash(&mut h);
        let marks_key = AgentRightPane::sandbox_marks_key(
            &pane.artifact_annotations,
            &sel.id,
            active_version,
            pinned_version,
        );
        HtmlLiveTarget {
            slot_key: h.finish(),
            source: current,
            artifact_id: &sel.id,
            active_version,
            pinned_version,
            marks_key,
            thumb_key: HtmlThumbKey {
                chat_id: chat_id.clone(),
                artifact_id: sel.id.clone(),
                content_hash: hash_artifact_text(current),
                is_dark: p.is_dark,
            },
        }
    });
    let ent = cx.entity().downgrade();
    sync_html_live(
        &mut pane.html_live,
        html_target,
        &pane.artifact_annotations,
        &pane.state,
        ent,
        window,
        cx,
    );

    let header = render_artifact_header(pane, sel, &header_model, is_dirty, p, cx);
    let save_bar = pane
        .artifact_editor
        .save_form_open
        .then(|| render_save_bar(pane, p, cx));
    let selection_box = (pane.artifact_editor.commenting_target == Some((CommentSide::New, 0)))
        .then(|| render_comment_box(pane, CommentSide::New, 0, p, cx));
    // An ultra-compact header folds its version pill and Reset into `Copy ⌄`.
    let folded = header_tier(pane) == HeaderTier::UltraCompact;
    let pane_w = artifact_pane_width(pane);
    let menu_overlay = pane.artifact_editor.open_menu.map(|menu| {
        render_header_menu_overlay(
            pane,
            &HeaderMenuCtx {
                menu,
                selected: sel,
                current,
                show_toc: header_model.show_toc_toggle,
                version_row: (header_model.version_chip_label.as_ref())
                    .filter(|_| folded)
                    .map(|v| format!("Version history ({v})")),
                show_reset: folded && (is_dirty || !comments.is_empty()),
                card_max_w: if pane_w > 0.0 {
                    (pane_w - 16.0).max(160.0)
                } else {
                    320.0
                },
            },
            p,
            cx,
        )
    });
    let body = match effective_mode {
        ArtifactViewMode::Preview if is_html => {
            let live = match &pane.html_live {
                Some((_, Ok(preview))) => Ok(preview),
                Some((_, Err(reason))) => Err(reason.as_str()),
                None => Err("Sandboxed preview is not running."),
            };
            let html = render_html_preview(&format!("rp-art-v-{}", sel.id), live, p, cx);
            with_selection_layer(pane, sel, active_version, html, p, cx)
        }
        ArtifactViewMode::Preview => render_preview_mode(pane, sel, active_version, current, p, cx),
        ArtifactViewMode::Code => render_code_mode(pane, current, is_dirty, comments, p, cx),
        ArtifactViewMode::Diff => {
            render_diff_mode(pane, original, current, is_dirty, comments, p, cx)
        }
    };
    let comments_drawer = pane.artifact_editor.comments_open.then(|| {
        let empty_hint = if matches!(
            viewer_kind,
            ArtifactViewerKind::Markdown | ArtifactViewerKind::Html
        ) {
            SELECT_TEXT_COMMENT_HINT
        } else {
            "Use Code \u{2192} Line comments to comment on specific lines."
        };
        let ann_panel = pane.render_artifact_annotations_panel(
            sel,
            empty_hint,
            header_model.send_label.as_deref(),
            p,
            cx,
        );
        if comments.is_empty() {
            ann_panel
        } else {
            v_flex()
                .w_full()
                .flex_shrink_0()
                .child(ann_panel)
                .child(render_comments_drawer(comments, p, cx))
                .into_any_element()
        }
    });

    let active_sel = format!("rp-artifact-active-{}", sel.id);
    let body_stack = v_flex()
        .debug_selector(move || active_sel)
        .flex_1()
        .min_h_0()
        .relative()
        .child(body)
        .when_some(comments_drawer, |d, drawer| d.child(drawer))
        .when_some(menu_overlay, |d, menu| d.child(menu));
    v_flex()
        .flex_1()
        .min_h_0()
        .children(render_artifact_list(
            pane, &artifacts, &sel.id, &chat_id, p, cx,
        ))
        .child(header)
        .when_some(save_bar, |d, bar| d.child(bar))
        .when_some(selection_box, |d, bx| d.child(bx))
        .child(body_stack)
        .into_any_element()
}

/// Stacks a Preview body over its bounds tracker with the highlight-to-annotate popover for the
/// pane's live selection (Markdown text or HTML sandbox page).
fn with_selection_layer(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    active_version: u32,
    body: AnyElement,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let popover = pane
        .artifact_annotations
        .composer
        .is_none()
        .then_some(pane.artifact_editor.active_selection.as_ref())
        .flatten()
        .filter(|cap| cap.scope == SelectionScope::ArtifactPane && !cap.selected_text.is_empty())
        .map(|cap| pane.render_artifact_selection_popover(cap, sel, active_version, p, cx));
    let composer_overlay = pane.artifact_annotations.composer.clone().map(|comp| {
        let bounds = pane.artifact_annotations.preview_bounds.get();
        let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let (vw, vh) = if bw > 20.0 && bh > 20.0 {
            (bw, bh)
        } else {
            (480.0, 400.0)
        };
        let anchor = comp.read(cx).anchor();
        let width = comment_popover_width(vw);
        let pos = clamp_comment_popover(anchor.anchor_x, anchor.anchor_y, vw, vh);
        div()
            .id("rp-art-ann-composer-host")
            .absolute()
            .left(px(pos.left))
            .top(px(pos.top))
            .w(px(width))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(comp)
    });
    div()
        .flex_1()
        .min_h_0()
        .relative()
        .child(pane_bounds_tracker(pane, cx))
        .child(body)
        .when_some(popover, |d, pop| d.child(pop))
        .when_some(composer_overlay, |d, comp| d.child(comp))
        .into_any_element()
}

fn render_preview_mode(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    active_version: u32,
    current: &str,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let entity = cx.entity().downgrade();
    let on_selection: SelectionCaptureCallback = Rc::new(move |capture, _, cx| {
        let _ = entity.update(cx, |this, cx| {
            this.artifact_annotations.sandbox_copy_text = None;
            this.artifact_editor.active_selection = capture;
            cx.notify();
        });
    });
    let hooks = ArtifactBodyHooks {
        artifact: sel,
        content: current,
        annotation_marks: pane.artifact_annotation_marks(&sel.id, cx),
    };
    let scroller = v_flex()
        .id("rp-artifact-preview")
        .debug_selector(|| "rp-artifact-preview".into())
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
        ))
        .when(!is_media(sel.kind), |body| {
            body.child(render_reference_button(p, cx))
        });
    let scoped = scope_container(
        "rp-artifact-preview-scope",
        SelectionScope::ArtifactPane,
        Some(on_selection),
    )
    .size_full()
    .child(scroller);
    with_selection_layer(pane, sel, active_version, scoped.into_any_element(), p, cx)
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
