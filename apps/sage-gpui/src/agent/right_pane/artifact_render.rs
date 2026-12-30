use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Styled, div, prelude::*,
    px, relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Textarea;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::agent::chat_pane::annotations::{SELECT_TEXT_COMMENT_HINT, comment_card};
use crate::agent::chat_pane::selectable_md::{
    SelectionCaptureCallback, SelectionScope, pane_scope_container,
};
use crate::mermaid::viewers::{ArtifactViewerKind, HtmlThumbKey, render_html_preview};
use crate::theme::{MONO_FONT_FAMILY, SagePalette, ui_px};
use crate::ui::words;

use super::artifact_body::{
    build_media_artifact_context, render_artifact_body, render_reference_button, render_save_bar,
    resolve_viewer_kind,
};
use super::artifact_diff::{render_code_comment_gutter, render_diff_mode};
use super::artifact_explorer::render_artifact_explorer;
use super::artifact_list::render_artifact_list;
use super::artifact_menus::render_header_menu_overlay;
use super::artifact_model::{ArtifactOrigin, ArtifactViewMode, hash_artifact_text, is_media};
use super::artifact_sync::{HtmlLiveTarget, sync_html_live};
use super::artifact_toolbar::{ArtifactHeader, pane_bounds_tracker, render_artifact_header};
use super::artifact_writing::render_unsaved_text;
use super::artifacts::ChatArtifact;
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
    let chat_id = pane
        .state
        .read(cx)
        .active_chat_id
        .clone()
        .unwrap_or_default();
    pane.reading.open(&sel.id);
    if let ArtifactOrigin::Writing { is_patch } = sel.origin {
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
                sel.version,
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
    let active_version = pane.artifact_editor.selected_version.unwrap_or(sel.version);
    let header = ArtifactHeader::new(pane, sel, &chat_id, active_version);
    let mode = match pane.artifact_editor.mode {
        ArtifactViewMode::Diff if !header.show_diff => ArtifactViewMode::Preview,
        mode => mode,
    };
    let viewer_kind = resolve_viewer_kind(sel.kind, &sel.lang);
    let is_html = viewer_kind == ArtifactViewerKind::Html;
    let html_target = (is_html && mode == ArtifactViewMode::Preview && !current.trim().is_empty())
        .then(|| {
            let mut h = DefaultHasher::new();
            (&chat_id, &sel.id, active_version, current).hash(&mut h);
            HtmlLiveTarget {
                slot_key: h.finish(),
                source: current,
                artifact_id: &sel.id,
                version: u64::from(active_version.max(1)),
                pinned: pane.artifact_editor.selected_version.is_some(),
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

    let editor = &pane.artifact_editor;
    let save_bar = editor.save_form_open.then(|| render_save_bar(pane, p, cx));
    let menu = editor
        .open_menu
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
                let page = div().size_full().relative().child(html).children(code);
                with_selection_layer(pane, sel, active_version, page.into_any_element(), p, cx)
            }
        }
        ArtifactViewMode::Preview => {
            render_preview_mode(pane, &artifacts, sel, active_version, current, p, cx)
        }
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
        crate::widgets::render_streaming_widget_artifact(&sel.id, current, pane.state.clone(), p)
    } else if is_unsaved && sel.kind != "Markdown" {
        render_unsaved_text(pane, sel, p)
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

fn render_code_mode(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    active_version: u32,
    current: &str,
    is_dirty: bool,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let (lines, chars) = (current.lines().count().max(1), current.chars().count());
    let gutter_open = pane.artifact_editor.code_gutter_open;
    let (source, color) = if is_dirty {
        ("Modified", p.accent_text)
    } else {
        ("Source", p.text_muted)
    };
    let toggle_btn = Button::new("rp-art-code-gutter-toggle")
        .debug_selector(|| "rp-art-code-gutter-toggle".into())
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
    let stats = words(11.0, p.text_dim, format!("{lines} lines · {chars} chars"))
        .font_family(MONO_FONT_FAMILY);
    let status = h_flex()
        .flex_shrink_0()
        .justify_between()
        .gap(px(8.0))
        .px(px(10.0))
        .py(px(5.0))
        .border_b_1()
        .border_color(p.hairline)
        .child(
            h_flex()
                .gap(px(8.0))
                .child(words(11.0, color, source))
                .child(toggle_btn),
        )
        .child(stats);
    let body = if gutter_open {
        render_code_comment_gutter(pane, sel, active_version, current, p, cx)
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
