//! Core Artifact Preview body dispatcher: routes non-Markdown artifacts (`Mermaid`, `Svg`, `Csv`,
//! `Code`, `Image`, `Audio`, `Video`) to `mermaid::viewers::render_artifact_viewer`,
//! keeping Markdown Preview on scope-isolated `SelectableMarkdown` with persistent annotation
//! highlight marks. HTML Preview is the pane-owned live sandbox rendered by `artifact_render`.

use std::rc::Rc;

use gpui::{
    AnyElement, Context, Div, Entity, IntoElement, ParentElement, SharedString, Styled, div,
    prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Disableable as _, IconName, Sizable as _, h_flex, v_flex};

use crate::agent::chat_pane::selectable_md::{
    AnnotationMarks, SelectableMarkdown, SelectionCaptureCallback, SelectionScope,
    count_prose_matches, slice_marks_for_segment_with_counts,
};
use crate::mermaid::viewers::{
    ArtifactViewerInput, ArtifactViewerKind, ArtifactViewerOptions, render_artifact_viewer,
};
use crate::mermaid::{
    MarkdownSegment, needs_segments, render_diagram_canvas, split_mermaid_blocks,
};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::AgentRightPane;
use super::artifact_model::hash_artifact_text;
use super::artifacts::ChatArtifact;
use crate::ui::{ghost_icon_button, outlined_button};

/// Seam payload passed to [`render_artifact_body`] for multi-format viewer dispatch
/// (`DiagramCanvas`/`Csv`/`Html`/`Code`/`Media`), scope-isolated Markdown selection, and the
/// open annotations painted as persistent Markdown highlight marks.
pub(crate) struct ArtifactBodyHooks<'a> {
    pub artifact: &'a ChatArtifact,
    pub content: &'a str,
    pub annotation_marks: AnnotationMarks,
}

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

/// Renders the core artifact body: dispatches non-Markdown kinds to `mermaid::viewers`
/// while keeping Markdown Preview on scope-isolated `SelectableMarkdown`.
pub(crate) fn render_artifact_body(
    hooks: &ArtifactBodyHooks<'_>,
    state: Entity<WorkbenchState>,
    on_selection: SelectionCaptureCallback,
    p: &SagePalette,
) -> AnyElement {
    let (sel, current) = (hooks.artifact, hooks.content);
    let is_widget = sel.kind == "Widget";
    let viewer_kind = resolve_viewer_kind(sel.kind, sel.lang.as_str());
    let content_el = if is_widget {
        crate::widgets::render_widget_artifact(&sel.id, current, state, p)
    } else if viewer_kind != ArtifactViewerKind::Markdown {
        let opts =
            ArtifactViewerOptions::artifact_pane(format!("rp-art-v-{}", sel.id), sel.title.clone());
        let trimmed = current.trim();
        let input = match viewer_kind {
            ArtifactViewerKind::Mermaid => ArtifactViewerInput::Mermaid { source: current },
            ArtifactViewerKind::Svg => ArtifactViewerInput::Svg { source: current },
            ArtifactViewerKind::Csv => ArtifactViewerInput::Csv {
                source: current,
                delimiter: sel.lang.eq_ignore_ascii_case("tsv").then_some('\t'),
            },
            ArtifactViewerKind::Code => ArtifactViewerInput::Code {
                source: current,
                language: sel.lang.as_str(),
            },
            ArtifactViewerKind::Image => ArtifactViewerInput::Image {
                label: &sel.title,
                bytes: None,
                data_url: trimmed.starts_with("data:").then_some(trimmed),
                mime: None,
                dimensions: None,
            },
            ArtifactViewerKind::Audio => ArtifactViewerInput::Audio {
                title: &sel.title,
                format: sel.lang.as_str(),
                duration_secs: None,
                byte_len: Some(current.len()),
                source_url: (!trimmed.is_empty()).then_some(trimmed),
            },
            ArtifactViewerKind::Video => ArtifactViewerInput::Video {
                title: &sel.title,
                format: sel.lang.as_str(),
                duration_secs: None,
                dimensions: None,
                byte_len: Some(current.len()),
                source_url: (!trimmed.is_empty()).then_some(trimmed),
            },
            ArtifactViewerKind::Markdown | ArtifactViewerKind::Html => {
                unreachable!("Markdown and HTML previews render outside the viewer registry")
            }
        };
        render_artifact_viewer(input, opts, state, p)
    } else {
        render_markdown_artifact_body(hooks, state, on_selection, p)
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

fn render_markdown_artifact_body(
    hooks: &ArtifactBodyHooks<'_>,
    state: Entity<WorkbenchState>,
    on_selection: SelectionCaptureCallback,
    p: &SagePalette,
) -> AnyElement {
    let (sel, current) = (hooks.artifact, hooks.content);
    let hash = hash_artifact_text(current);
    let segs = (current.contains("```") || current.contains("<svg"))
        .then(|| split_mermaid_blocks(current))
        .filter(|s| needs_segments(s));
    if let Some(segs) = segs {
        let mut body = v_flex().w_full().gap(px(10.0));
        let mut all_prose_buf = String::new();
        for seg in &segs {
            if let MarkdownSegment::Prose(md) | MarkdownSegment::Drawing(md) = seg {
                all_prose_buf.push_str(md);
                all_prose_buf.push('\n');
            }
        }
        let all_prose: Rc<str> = Rc::from(all_prose_buf);
        let mut prefix_end = 0usize;
        let mut seen_before = vec![0usize; hooks.annotation_marks.marks.len()];
        for (idx, seg) in segs.into_iter().enumerate() {
            let id = format!("rp-art-md-{}-{hash}", sel.id);
            let keeps_lines = matches!(seg, MarkdownSegment::Drawing(_));
            let child = match seg {
                MarkdownSegment::Prose(md) | MarkdownSegment::Drawing(md) => {
                    let seg_marks = slice_marks_for_segment_with_counts(
                        &hooks.annotation_marks,
                        &md,
                        &mut seen_before,
                    );
                    let seg_prefix_end = prefix_end;
                    prefix_end += md.len() + 1;
                    let prose_ref = Rc::clone(&all_prose);
                    let cb = on_selection.clone();
                    let seg_on_sel: SelectionCaptureCallback = Rc::new(move |mut cap, w, cx| {
                        if let Some(c) = cap.as_mut() {
                            let before =
                                count_prose_matches(&prose_ref[..seg_prefix_end], &c.selected_text);
                            c.occurrence = Some(c.occurrence.unwrap_or(0) + before);
                        }
                        cb(cap, w, cx);
                    });
                    SelectableMarkdown::new(
                        SharedString::from(format!("{id}-p{idx}")),
                        md,
                        SelectionScope::ArtifactPane,
                    )
                    .keep_lines(keeps_lines)
                    .on_selection_change(seg_on_sel)
                    .annotation_marks(seg_marks)
                    .into_any_element()
                }
                MarkdownSegment::Mermaid(src) => render_diagram_canvas(
                    format!("{id}-m{idx}"),
                    &src,
                    false,
                    &sel.title,
                    state.clone(),
                    p,
                ),
                MarkdownSegment::Svg(src) => render_diagram_canvas(
                    format!("{id}-s{idx}"),
                    &src,
                    true,
                    &sel.title,
                    state.clone(),
                    p,
                ),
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
        .annotation_marks(hooks.annotation_marks.clone())
        .into_any_element()
    }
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
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .text_size(px(11.0))
                .text_color(p.text_muted)
                .flex_shrink_0()
                .child("Workspace path"),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(Input::new(&pane.artifact_editor.save_path_input).xsmall()),
        )
        .child(confirm)
        .child(close);
    let banner = pane
        .artifact_editor
        .pending_overwrite_path
        .as_ref()
        .map(|path| render_overwrite_banner(path, saving, p, cx));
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
        .when_some(banner, |d, b| d.child(b))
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
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .bg(p.subcard)
        .border_1()
        .border_color(p.danger)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(11.0))
                .text_color(p.danger)
                .child(format!("File already exists: {path}")),
        )
        .child(
            h_flex()
                .flex_shrink_0()
                .gap(px(4.0))
                .child(overwrite)
                .child(cancel),
        )
}
