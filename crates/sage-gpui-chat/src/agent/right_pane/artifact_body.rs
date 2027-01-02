use std::rc::Rc;

use gpui::{
    AnyElement, Context, Div, IntoElement, ParentElement, StatefulInteractiveElement as _, Styled,
    div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Disableable as _, IconName, Sizable as _, h_flex, v_flex};

use crate::agent::chat_pane::selectable_md::SelectionCaptureCallback;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_diagrams::mermaid::viewers::{
    ArtifactFile, ArtifactViewerKind, MediaArtifactContext, MediaGalleryItem,
};
use sage_gpui_diagrams::mermaid::{DiagramCanvasOptions, render_diagram_canvas_with_options};

use super::AgentRightPane;
use super::artifact_markdown::{
    MarkdownBodyArgs, render_markdown_artifact_body, render_selectable_summary,
};
use super::artifact_model::ArtifactOrigin;
use super::artifacts::ChatArtifact;
use super::workspace_preview_cache::workspace_media_manifest_json;
use sage_gpui_core::ui::{ghost_icon_button, outlined_button, words};

pub(super) fn resolve_viewer_kind(kind: &str, lang: &str) -> ArtifactViewerKind {
    match kind {
        "Mermaid" => ArtifactViewerKind::Mermaid,
        "SVG" => ArtifactViewerKind::Svg,
        "CSV" => ArtifactViewerKind::Csv,
        "HTML" => ArtifactViewerKind::Html,
        "Code" => ArtifactViewerKind::Code,
        "Image" => ArtifactViewerKind::Image,
        "Audio" => ArtifactViewerKind::Audio,
        "Video" => ArtifactViewerKind::Video,
        _ => ArtifactViewerKind::from_kind_str(lang),
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "artifact body renderer threads preview marks, scroll, TOC jump, and node hooks"
)]
pub(super) fn render_artifact_body(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    current: &str,
    active_version: u32,
    media_ctx: Option<MediaArtifactContext>,
    on_selection: SelectionCaptureCallback,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let text_id = &pane.reading.text_id;
    let marks = pane.artifact_annotation_marks(&sel.id, cx);
    let scroll = pane.reading.scroll.clone();
    let state = pane.state.clone();
    let is_unsaved = matches!(sel.origin, ArtifactOrigin::Writing { .. });
    let is_widget = sel.kind == "Widget";
    let viewer_kind = resolve_viewer_kind(sel.kind, sel.lang.as_str());
    let summary = sel.summary.as_deref().filter(|s| !s.trim().is_empty());
    if !is_widget && viewer_kind == ArtifactViewerKind::Markdown {
        return render_markdown_artifact_body(
            MarkdownBodyArgs {
                pane,
                sel,
                active_version,
                current,
                summary,
                is_unsaved,
                marks,
                on_selection,
                p,
            },
            cx,
        );
    }
    let content = if is_widget {
        let hooks = (!is_unsaved).then(|| {
            pane.widget_annotation_hooks(
                sel,
                active_version,
                marks.clone(),
                on_selection.clone(),
                cx,
            )
        });
        sage_gpui_diagrams::widgets::render_widget_artifact_with_annotations(
            &sel.id, current, state, hooks, p,
        )
    } else if matches!(
        viewer_kind,
        ArtifactViewerKind::Mermaid | ArtifactViewerKind::Svg
    ) {
        let mut opts = DiagramCanvasOptions::artifact_pane(
            format!("rp-art-v-{}", sel.id),
            current,
            viewer_kind == ArtifactViewerKind::Svg,
            &sel.title,
        )
        .with_fill_pane_height();
        let node_hooks = pane.diagram_node_hooks(sel, active_version, cx);
        opts = opts.with_node_annotations(node_hooks);
        render_diagram_canvas_with_options(opts, state, p)
    } else {
        let file = ArtifactFile {
            id: format!("rp-art-v-{}", sel.id),
            title: sel.title.clone(),
            text: current.to_owned().into(),
            language: sel.lang.clone(),
            state,
            palette: *p,
            media_ctx,
        };
        file.render(viewer_kind)
    };
    let Some(summary) = summary else {
        return content;
    };
    v_flex()
        .w_full()
        .gap(px(10.0))
        .child(render_selectable_summary(
            text_id,
            summary,
            scroll,
            marks,
            on_selection,
            p,
        ))
        .child(content)
        .into_any_element()
}

pub(super) fn build_media_artifact_context(
    pane: &AgentRightPane,
    artifacts: &[ChatArtifact],
    sel: &ChatArtifact,
    active_version: u32,
    cx: &Context<AgentRightPane>,
) -> Option<MediaArtifactContext> {
    if resolve_viewer_kind(sel.kind, &sel.lang) != ArtifactViewerKind::Image {
        return None;
    }
    let spatial_notes = pane.artifact_annotations.store.open_notes_for(&sel.id);
    let gallery_items = artifacts
        .iter()
        .filter(|a| resolve_viewer_kind(a.kind, &a.lang) == ArtifactViewerKind::Image)
        .map(|a| {
            let content = if a.markdown.trim().is_empty()
                && let ArtifactOrigin::WorkspaceFile { resource, .. } = &a.origin
            {
                workspace_media_manifest_json(resource, &a.lang).unwrap_or_default()
            } else {
                a.markdown.clone()
            };
            MediaGalleryItem {
                id: a.id.clone(),
                title: a.title.clone(),
                lang: a.lang.clone(),
                content,
                selected: a.id == sel.id,
            }
        })
        .collect();
    let create_pane = cx.entity().downgrade();
    let focus_pane = create_pane.clone();
    let select_pane = create_pane.clone();
    let art = sel.clone();
    Some(MediaArtifactContext {
        artifact_id: sel.id.clone(),
        spatial_notes,
        gallery_items,
        on_spatial_create: Rc::new(move |spatial, pt, window, cx| {
            let art = art.clone();
            let _ = create_pane.update(cx, |pane, cx| {
                pane.open_spatial_artifact_comment(&art, active_version, spatial, pt, window, cx);
            });
        }),
        on_spatial_focus: Rc::new(move |ann_id, _, cx| {
            let _ = focus_pane.update(cx, |pane, cx| {
                pane.focus_artifact_annotation(&ann_id, cx);
            });
        }),
        on_select_gallery_artifact: Rc::new(move |art_id, _, cx| {
            let _ = select_pane.update(cx, |pane, cx| {
                pane.select_artifact(art_id, cx);
            });
        }),
    })
}

pub(super) fn render_reference_button(
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> impl IntoElement + use<> {
    h_flex().child(
        outlined_button("rp-art-reference", "Reference in chat", p)
            .on_click(cx.listener(|t, _, _, cx| t.reference_artifact_in_chat(cx))),
    )
}

pub(super) fn render_save_bar(
    pane: &AgentRightPane,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let saving = pane.artifact_editor.save_task.is_some();
    let confirm = Button::new("rp-art-save-confirm")
        .xsmall()
        .primary()
        .disabled(saving)
        .icon(IconName::Check)
        .label(if saving { "Saving…" } else { "Save file" })
        .on_click(cx.listener(|t, _, _, cx| {
            t.save_artifact_to_workspace_with_overwrite(false, cx);
        }));
    let close = ghost_icon_button("rp-art-save-close", IconName::Close, "Close save bar").on_click(
        cx.listener(|t, _, _, cx| {
            t.artifact_editor.save_form_open = false;
            t.artifact_editor.pending_overwrite_path = None;
            cx.notify();
        }),
    );
    let path_row = h_flex()
        .w_full()
        .gap(px(6.0))
        .child(words(11.0, p.text_muted, "Workspace path").flex_shrink_0())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(Input::new(&pane.artifact_editor.save_path_input).xsmall()),
        )
        .child(confirm)
        .child(close);
    let existing = pane.artifact_editor.pending_overwrite_path.as_deref();
    v_flex()
        .w_full()
        .flex_shrink_0()
        .gap(px(6.0))
        .px(px(10.0))
        .py(px(6.0))
        .bg(p.composer)
        .border_b_1()
        .border_color(p.hairline)
        .child(path_row)
        .children(existing.map(|path| render_overwrite_banner(path, saving, p, cx)))
        .into_any_element()
}

fn render_overwrite_banner(
    path: &str,
    saving: bool,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Div {
    let overwrite = Button::new("rp-art-overwrite-confirm")
        .xsmall()
        .danger()
        .disabled(saving)
        .label("Overwrite")
        .on_click(cx.listener(|t, _, _, cx| {
            t.save_artifact_to_workspace_with_overwrite(true, cx);
        }));
    let cancel = Button::new("rp-art-overwrite-cancel")
        .xsmall()
        .ghost()
        .label("Cancel")
        .on_click(cx.listener(|t, _, _, cx| {
            t.artifact_editor.pending_overwrite_path = None;
            cx.notify();
        }));
    h_flex()
        .w_full()
        .justify_between()
        .gap(px(6.0))
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .bg(p.subcard)
        .border_1()
        .border_color(p.danger)
        .child(
            words(11.0, p.danger, format!("File already exists: {path}"))
                .flex_1()
                .min_w_0()
                .truncate(),
        )
        .child(
            h_flex()
                .flex_shrink_0()
                .gap(px(4.0))
                .child(overwrite)
                .child(cancel),
        )
}
