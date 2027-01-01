use std::rc::Rc;

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Styled, div, prelude::*,
    px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{IconName, v_flex};

use crate::agent::chat_pane::annotations::{SELECT_TEXT_COMMENT_HINT, comment_card};
use crate::agent::chat_pane::selectable_md::{
    SelectionCaptureCallback, SelectionScope, pane_scope_container,
};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_diagrams::mermaid::viewers::{ArtifactViewerKind, HtmlThumbKey, render_html_preview};
use sage_gpui_diagrams::widgets::render_streaming_widget_artifact;

use super::artifact_body::{
    build_media_artifact_context, render_artifact_body, render_reference_button, render_save_bar,
    resolve_viewer_kind,
};
use super::artifact_diff::render_diff_mode;
use super::artifact_explorer::render_artifact_explorer;
use super::artifact_list::render_artifact_list;
use super::artifact_media_live::{render_av_media_body, render_code_mode};
use super::artifact_menus::render_header_menu_overlay;
use super::artifact_model::{ArtifactOrigin, ArtifactViewMode, hash_artifact_text, is_media};
use super::artifact_sync::{HtmlLiveTarget, HtmlSlotKey, sync_html_live};
use super::artifact_toolbar::{ArtifactHeader, pane_bounds_tracker, render_artifact_header};
use super::artifact_writing::render_unsaved_text;
use super::artifacts::ChatArtifact;
use super::html_spatial_comments::render_html_spatial_overlay;
use super::workspace_preview_cache::render_workspace_preview_fallback;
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
    let previewed = pane.previewed_artifact(&artifacts);
    let (Some(sel), false) = (previewed, pane.artifact_explorer.open) else {
        pane.drop_html_live_capturing_thumb(cx);
        return render_artifact_explorer(pane, &artifacts, previewed.is_some(), p, cx);
    };
    let chat_id = (pane.state.read(cx).active_chat_id)
        .clone()
        .unwrap_or_default();
    pane.reading.open(&sel.id);
    let is_writing = matches!(sel.origin, ArtifactOrigin::Writing { .. });
    let viewer_kind = resolve_viewer_kind(sel.kind, &sel.lang);
    let is_html = viewer_kind == ArtifactViewerKind::Html;
    let keeps_live_html = is_writing
        && is_html
        && pane
            .html_live
            .as_ref()
            .is_some_and(|(k, r)| r.is_ok() && k.chat_id == chat_id && k.artifact_id == sel.id);
    if let ArtifactOrigin::Writing { is_patch } = sel.origin
        && !keeps_live_html
    {
        pane.reading.show_unsaved(is_patch);
        pane.drop_html_live_capturing_thumb(cx);
        let header = ArtifactHeader::new(pane, sel, &chat_id, sel.version);
        return v_flex()
            .flex_1()
            .min_h_0()
            .children(render_artifact_list(
                pane, &artifacts, &sel.id, &chat_id, p, window, cx,
            ))
            .child(render_artifact_header(pane, sel, &header, p, cx))
            .child(render_preview_mode(
                pane,
                &artifacts,
                sel,
                (sel.version, 0),
                &sel.markdown,
                p,
                cx,
            ))
            .into_any_element();
    }
    let draft = pane.artifact_editor.draft_for(&chat_id, &sel.id);
    let original = draft.map(|d| d.original.as_str()).unwrap_or(&sel.markdown);
    let current = draft.map(|d| d.edited.as_str()).unwrap_or(&sel.markdown);
    let is_dirty = draft.is_some_and(|d| d.is_dirty());
    let shown_ver = sel
        .version
        .saturating_sub(u32::from(keeps_live_html))
        .max(1);
    let active_version = pane.artifact_editor.selected_version.unwrap_or(shown_ver);
    let header = ArtifactHeader::new(pane, sel, &chat_id, active_version);
    let mode = match pane.artifact_editor.mode {
        ArtifactViewMode::Diff if !header.show_diff => ArtifactViewMode::Preview,
        mode => mode,
    };
    let is_av_media = matches!(
        viewer_kind,
        ArtifactViewerKind::Audio | ArtifactViewerKind::Video
    );
    let content_hash = if (is_html && !keeps_live_html) || is_av_media {
        hash_artifact_text(current)
    } else {
        0
    };
    let slot_key = HtmlSlotKey {
        chat_id: chat_id.clone(),
        artifact_id: sel.id.clone(),
    };
    let media_key = super::artifact_media_live::MediaSlotKey {
        chat_id: chat_id.clone(),
        artifact_id: sel.id.clone(),
        version: active_version,
        content_hash,
    };
    if mode != ArtifactViewMode::Preview
        || !is_av_media
        || pane
            .media_live
            .as_ref()
            .is_some_and(|slot| slot.key() != &media_key)
    {
        pane.media_live = None;
    }
    super::artifact_media_live::sync_html_ui_owner(
        &mut pane.html_ui,
        is_html && mode == ArtifactViewMode::Preview,
        &slot_key,
    );
    if !keeps_live_html {
        let html_target = (is_html
            && mode == ArtifactViewMode::Preview
            && !current.trim().is_empty())
        .then(|| HtmlLiveTarget {
            slot_key,
            source: current,
            title: &sel.title,
            artifact_id: &sel.id,
            version: u64::from(active_version.max(1)),
            pinned: pane.artifact_editor.selected_version.is_some(),
            dark: p.is_dark,
            thumb_key: HtmlThumbKey {
                chat_id: chat_id.clone(),
                artifact_id: sel.id.clone(),
                content_hash,
                is_dark: p.is_dark,
            },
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
    }

    let editor = &pane.artifact_editor;
    let save_bar = (!is_writing && editor.save_form_open).then(|| render_save_bar(pane, p, cx));
    let menu = editor
        .open_menu
        .filter(|_| !is_writing)
        .map(|menu| render_header_menu_overlay(pane, menu, sel, current, &header, p, cx));
    let body = match mode {
        ArtifactViewMode::Preview if is_html => {
            if let Some(fallback) = render_workspace_preview_fallback(pane, sel, p, cx) {
                render_reading(pane, fallback, None, p)
            } else {
                let live = match &pane.html_live {
                    Some((_, Ok(preview))) => Ok(preview),
                    Some((_, Err(reason))) => Err(reason.as_str()),
                    None => Err("Sandboxed preview is not running."),
                };
                let html = render_html_preview(&format!("rp-art-v-{}", sel.id), live, p, cx);
                let is_drawn = live.map_or(true, |preview| preview.shows_page(cx));
                let code = pane.reading.keeps_code_until(is_drawn).then(|| {
                    let text = render_unsaved_text(pane, sel, p);
                    let code = render_reading(pane, text, None, p);
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .bg(p.window)
                        .child(code)
                });
                let scroll = match &pane.html_live {
                    Some((_, Ok(preview))) => preview.scroll_offset(cx),
                    _ => (0.0, 0.0),
                };
                let spatial = render_html_spatial_overlay(pane, sel, active_version, scroll, p, cx);
                let page = div()
                    .size_full()
                    .relative()
                    .child(html)
                    .children(code)
                    .child(spatial);
                with_selection_layer(pane, sel, active_version, page.into_any_element(), p, cx)
            }
        }
        ArtifactViewMode::Preview => render_preview_mode(
            pane,
            &artifacts,
            sel,
            (active_version, content_hash),
            current,
            p,
            cx,
        ),
        ArtifactViewMode::Code => {
            render_code_mode(pane, sel, active_version, current, is_dirty, p, cx)
        }
        ArtifactViewMode::Diff => render_diff_mode(
            pane,
            sel,
            active_version,
            original,
            current,
            is_dirty,
            p,
            cx,
        ),
    };
    let comments_drawer = pane.artifact_editor.comments_open.then(|| {
        let empty_hint = match viewer_kind {
            ArtifactViewerKind::Markdown | ArtifactViewerKind::Html => SELECT_TEXT_COMMENT_HINT,
            ArtifactViewerKind::Mermaid | ArtifactViewerKind::Svg => {
                "Click Annotate (or right-click any node) to comment on diagram nodes."
            }
            ArtifactViewerKind::Image => {
                "Click Comment on the image to drop a pin or drag a region."
            }
            _ => "Use Code \u{2192} Line comments to comment on specific lines.",
        };
        let send_label = header.send_label.as_deref();
        pane.render_comments_drawer(sel, empty_hint, send_label, p, cx)
    });

    let active = format!("rp-artifact-active-{}", sel.id);
    v_flex()
        .flex_1()
        .min_h_0()
        .children(render_artifact_list(
            pane, &artifacts, &sel.id, &chat_id, p, window, cx,
        ))
        .child(render_artifact_header(pane, sel, &header, p, cx))
        .children(save_bar)
        .child(
            v_flex()
                .debug_selector(move || active)
                .flex_1()
                .min_h_0()
                .relative()
                .child(body)
                .children(comments_drawer)
                .children(menu),
        )
        .into_any_element()
}

fn with_selection_layer(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    active_version: u32,
    body: AnyElement,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let notes = &pane.artifact_annotations;
    let composer = pane.comment_box(&sel.id, cx);
    let selection = pane.artifact_editor.active_selection.as_ref();
    let popover = selection
        .filter(|cap| {
            composer.is_none()
                && cap.scope == SelectionScope::ArtifactPane
                && !cap.selected_text.is_empty()
        })
        .map(|cap| pane.render_artifact_selection_popover(cap, sel, active_version, p, cx));
    let composer = composer.cloned().map(|composer| {
        let anchor = composer.read(cx).anchor();
        let (at, size) = ((anchor.anchor_x, anchor.anchor_y), notes.preview_size());
        comment_card("rp-art-ann-composer-host", composer, at, size)
    });
    div()
        .flex_1()
        .min_h_0()
        .relative()
        .child(pane_bounds_tracker(pane, cx))
        .child(body)
        .children(popover)
        .children(composer)
        .into_any_element()
}

fn render_preview_mode(
    pane: &AgentRightPane,
    artifacts: &[ChatArtifact],
    sel: &ChatArtifact,
    version_and_hash: (u32, u64),
    current: &str,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let (active_version, content_hash) = version_and_hash;
    let entity = cx.entity().downgrade();
    let on_selection: SelectionCaptureCallback = Rc::new(move |capture, _, cx| {
        let _ = entity.update(cx, |this, cx| {
            this.artifact_annotations.sandbox_copy_text = None;
            this.artifact_editor.active_selection = capture;
            cx.notify();
        });
    });
    let is_unsaved = matches!(sel.origin, ArtifactOrigin::Writing { .. });
    let media_ctx = (!is_unsaved)
        .then(|| build_media_artifact_context(pane, artifacts, sel, active_version, cx))
        .flatten();
    let ws_fallback = (!is_unsaved)
        .then(|| render_workspace_preview_fallback(pane, sel, p, cx))
        .flatten();
    let body = if let Some(fallback) = ws_fallback {
        return render_reading(pane, fallback, None, p);
    } else if is_unsaved && sel.kind == "Widget" {
        render_streaming_widget_artifact(&sel.id, current, pane.state.clone(), p)
    } else if is_unsaved && sel.kind != "Markdown" {
        render_unsaved_text(pane, sel, p)
    } else if matches!(
        resolve_viewer_kind(sel.kind, &sel.lang),
        ArtifactViewerKind::Audio | ArtifactViewerKind::Video
    ) {
        let is_audio = resolve_viewer_kind(sel.kind, &sel.lang) == ArtifactViewerKind::Audio;
        render_av_media_body(
            pane,
            sel,
            (active_version, content_hash),
            is_audio,
            current,
            p,
            cx,
        )
    } else {
        render_artifact_body(
            pane,
            sel,
            current,
            active_version,
            media_ctx,
            on_selection.clone(),
            p,
            cx,
        )
    };
    if is_unsaved {
        let reading = render_reading(pane, body, None, p);
        return div()
            .debug_selector(|| "rp-artifact-writing".into())
            .flex_1()
            .min_h_0()
            .child(reading)
            .into_any_element();
    }
    let body = v_flex()
        .gap(px(12.0))
        .child(body)
        .when(!is_media(sel.kind), |body| {
            body.child(render_reference_button(p, cx))
        });
    let reading = render_reading(pane, body.into_any_element(), Some(on_selection), p);
    with_selection_layer(pane, sel, active_version, reading, p, cx)
}

fn render_reading(
    pane: &AgentRightPane,
    body: AnyElement,
    on_selection: Option<SelectionCaptureCallback>,
    p: &SagePalette,
) -> AnyElement {
    let scroller = div()
        .id("rp-artifact-preview")
        .debug_selector(|| "rp-artifact-preview".into())
        .size_full()
        .p(px(14.0))
        .text_size(ui_px(13.5))
        .line_height(ui_px(22.0))
        .text_color(p.text_primary)
        .overflow_y_scroll()
        .track_scroll(&pane.reading.scroll)
        .child(body);
    let scope = SelectionScope::ArtifactPane;
    pane_scope_container("rp-artifact-preview-scope", scope, on_selection)
        .size_full()
        .relative()
        .child(scroller)
        .vertical_scrollbar(&pane.reading.scroll)
        .into_any_element()
}
