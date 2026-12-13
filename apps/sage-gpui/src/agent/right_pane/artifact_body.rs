//! Core Artifact Preview body dispatcher: routes non-Markdown artifacts (`Mermaid`, `Svg`, `Csv`,
//! `Code`, `Html`, `Image`, `Audio`, `Video`) to `mermaid::viewers::render_artifact_viewer`,
//! keeping Markdown Preview on scope-isolated `SelectableMarkdown`.

use gpui::{AnyElement, Entity, IntoElement, ParentElement, SharedString, Styled, div, px};
use gpui_component::v_flex;

use crate::agent::chat_pane::selectable_md::{
    SelectableMarkdown, SelectionCapture, SelectionCaptureCallback, SelectionScope,
};
use crate::mermaid::viewers::{
    ArtifactViewerInput, ArtifactViewerKind, ArtifactViewerOptions, render_artifact_viewer,
};
use crate::mermaid::{
    MarkdownSegment, has_mermaid_blocks, render_diagram_canvas, split_mermaid_blocks,
};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::artifact_model::{ArtifactComment, hash_artifact_text};
use super::artifacts::ChatArtifact;

/// Seam payload passed to [`render_artifact_body`] for multi-format viewer dispatch
/// (`DiagramCanvas`/`Csv`/`Html`/`Code`/`Media`) and scope-isolated Markdown selection.
pub(crate) struct ArtifactBodyHooks<'a> {
    pub artifact: &'a ChatArtifact,
    pub content: &'a str,
    pub selection_state: Option<&'a SelectionCapture>,
    pub annotations_state: &'a [ArtifactComment],
}

fn resolve_viewer_kind(kind: &str, lang: &str) -> ArtifactViewerKind {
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
    let _annotation_count = hooks.annotations_state.len();
    let viewer_kind = resolve_viewer_kind(sel.kind, sel.lang.as_str());
    let content_el = if viewer_kind != ArtifactViewerKind::Markdown {
        let opts =
            ArtifactViewerOptions::artifact_pane(format!("rp-art-v-{}", sel.id), sel.title.clone());
        let trimmed = current.trim();
        let input = match viewer_kind {
            ArtifactViewerKind::Mermaid => ArtifactViewerInput::Mermaid { source: current },
            ArtifactViewerKind::Svg => ArtifactViewerInput::Svg { source: current },
            ArtifactViewerKind::Html => ArtifactViewerInput::Html { source: current },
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
            ArtifactViewerKind::Markdown => unreachable!(),
        };
        render_artifact_viewer(input, opts, state, p)
    } else {
        render_markdown_artifact_body(sel, current, state, on_selection, p)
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
    sel: &ChatArtifact,
    current: &str,
    state: Entity<WorkbenchState>,
    on_selection: SelectionCaptureCallback,
    p: &SagePalette,
) -> AnyElement {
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
        .into_any_element()
    }
}
