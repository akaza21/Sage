use std::rc::Rc;

use gpui::{
    AnyElement, Context, Div, Entity, IntoElement, ParentElement, ScrollHandle, Styled, div,
    prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Disableable as _, IconName, Sizable as _, h_flex, v_flex};

use crate::agent::chat_pane::selectable_md::{
    AnnotationMarks, SelectableMarkdown, SelectionCaptureCallback, SelectionScope, marks_in_parts,
    places_in_parts,
};
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_diagrams::mermaid::viewers::{
    ArtifactFile, ArtifactViewerKind, MediaArtifactContext, MediaGalleryItem,
};
use sage_gpui_diagrams::mermaid::{
    DiagramCanvasOptions, MarkdownSegment, needs_segments, render_diagram_canvas,
    render_diagram_canvas_with_options, split_mermaid_blocks,
};

use super::AgentRightPane;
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
    let toc_jump = pane.reading.toc_jump;
    let state = pane.state.clone();
    let is_widget = sel.kind == "Widget";
    let viewer_kind = resolve_viewer_kind(sel.kind, sel.lang.as_str());
    let content = if is_widget {
        sage_gpui_diagrams::widgets::render_widget_artifact(&sel.id, current, state, p)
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
    } else if viewer_kind != ArtifactViewerKind::Markdown {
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
    } else {
        render_markdown_artifact_body(
            sel,
            text_id,
            current,
            marks,
            scroll,
            toc_jump,
            state,
            on_selection,
            p,
        )
    };
    let Some(summary) = sel.summary.as_deref().filter(|s| !s.trim().is_empty()) else {
        return content;
    };
    v_flex()
        .w_full()
        .gap(px(10.0))
        .child(
            div()
                .pb(px(6.0))
                .border_b_1()
                .border_color(p.hairline)
                .text_size(ui_px(12.0))
                .text_color(p.text_muted)
                .child(summary.to_owned()),
        )
        .child(content)
        .into_any_element()
}

fn segment_local_line(
    full: &str,
    cursor: &mut usize,
    part: &str,
    toc_jump: Option<(usize, u64)>,
) -> Option<(usize, u64)> {
    let start_byte = full[*cursor..].find(part).map(|rel| *cursor + rel);
    let start_line = match start_byte {
        Some(at) => {
            *cursor = at + part.len();
            full[..at].bytes().filter(|&b| b == b'\n').count() + 1
        }
        None => {
            full[..(*cursor).min(full.len())]
                .bytes()
                .filter(|&b| b == b'\n')
                .count()
                + 1
        }
    };
    let line_count = part.split('\n').count().max(1);
    let (target_line, nonce) = toc_jump?;
    (target_line >= start_line && target_line < start_line + line_count)
        .then_some((target_line - start_line + 1, nonce))
}

#[expect(
    clippy::too_many_arguments,
    reason = "markdown body threads marks, scroll, TOC jump, and selection callback"
)]
fn render_markdown_artifact_body(
    sel: &ChatArtifact,
    id: &str,
    current: &str,
    marks: AnnotationMarks,
    scroll: ScrollHandle,
    toc_jump: Option<(usize, u64)>,
    state: Entity<WorkbenchState>,
    on_selection: SelectionCaptureCallback,
    p: &SagePalette,
) -> AnyElement {
    let text = |id: String, md: String, on_selection, marks, jump| {
        SelectableMarkdown::new(id, md, SelectionScope::ArtifactPane)
            .reveal_in(scroll.clone())
            .jump_to_heading(jump)
            .on_selection_change(on_selection)
            .annotation_marks(marks)
    };
    let segments = (current.contains("```") || current.contains("<svg"))
        .then(|| split_mermaid_blocks(current))
        .filter(|segments| needs_segments(segments));
    let Some(segments) = segments else {
        return text(
            id.to_owned(),
            current.to_owned(),
            on_selection,
            marks,
            toc_jump,
        )
        .into_any_element();
    };
    let prose = segments.iter().filter_map(|segment| match segment {
        MarkdownSegment::Prose(md) | MarkdownSegment::Drawing(md) => Some(md.clone()),
        _ => None,
    });
    let parts: Rc<[String]> = prose.collect();
    let mut marks_of = marks_in_parts(&marks, &parts).into_iter().enumerate();
    let mut cursor = 0usize;
    let children = segments
        .into_iter()
        .enumerate()
        .filter_map(|(idx, segment)| {
            let keeps_lines = matches!(segment, MarkdownSegment::Drawing(_));
            let (tag, source, is_svg) = match segment {
                MarkdownSegment::Prose(md) | MarkdownSegment::Drawing(md) => {
                    let (part, marks) = marks_of.next()?;
                    let local_jump = segment_local_line(current, &mut cursor, &md, toc_jump);
                    let (parts, report) = (Rc::clone(&parts), on_selection.clone());
                    let on_selection: SelectionCaptureCallback = Rc::new(move |mut cap, w, cx| {
                        if let Some(c) = cap.as_mut() {
                            let place = (part, c.occurrence.unwrap_or(0));
                            let mut places = places_in_parts(&parts, &c.selected_text).into_iter();
                            c.occurrence = places.position(|known| known == place);
                        }
                        report(cap, w, cx);
                    });
                    let text = text(format!("{id}-p{idx}"), md, on_selection, marks, local_jump);
                    return Some(text.keep_lines(keeps_lines).into_any_element());
                }
                MarkdownSegment::Mermaid(source) => ("m", source, false),
                MarkdownSegment::Svg(source) => ("s", source, true),
            };
            let id = format!("{id}-{tag}{idx}");
            let canvas = render_diagram_canvas(id, &source, is_svg, &sel.title, state.clone(), p);
            Some(canvas)
        });
    v_flex()
        .w_full()
        .gap(px(10.0))
        .children(children)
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
