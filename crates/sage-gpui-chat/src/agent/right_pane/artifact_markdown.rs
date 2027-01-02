//! Markdown artifact preview renderer with selectable summary, per-block hover gutter `+`,
//! persisted line-note pills, cross-block marks, and embedded Mermaid/SVG canvases.

use std::rc::Rc;

use gpui::{AnyElement, Context, ScrollHandle, SharedString, div, prelude::*, px};
use gpui_component::{h_flex, v_flex};
use sage_core::artifacts::{StructuredArtifactAnchor, parse_structured_anchor};

use crate::agent::chat_pane::selectable_md::{
    AnnotationMarks, SelectableMarkdown, SelectionCaptureCallback, SelectionScope, places_in_parts,
};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_diagrams::mermaid::{
    MarkdownSegment, needs_segments, render_diagram_canvas, split_mermaid_blocks,
};

use super::AgentRightPane;
use super::artifact_annotation_targets::{MarkdownGutterRow, render_markdown_gutter_col};
use super::artifacts::ChatArtifact;
use super::markdown_blocks::{clean_excerpt, marks_for_parts, split_markdown_blocks};

pub(super) fn render_selectable_summary(
    text_id: &str,
    summary: &str,
    scroll: ScrollHandle,
    marks: AnnotationMarks,
    on_selection: SelectionCaptureCallback,
    p: &SagePalette,
) -> AnyElement {
    div()
        .id(SharedString::from(format!("{text_id}-summary-wrap")))
        .debug_selector(|| "rp-artifact-summary".into())
        .w_full()
        .pb(px(6.0))
        .border_b_1()
        .border_color(p.hairline)
        .text_size(ui_px(12.0))
        .text_color(p.text_muted)
        .child(
            SelectableMarkdown::new(
                format!("{text_id}-summary"),
                summary.to_owned(),
                SelectionScope::ArtifactPane,
            )
            .reveal_in(scroll)
            .on_selection_change(on_selection)
            .annotation_marks(marks),
        )
        .into_any_element()
}

fn segment_start_line(full: &str, cursor: &mut usize, part: &str) -> usize {
    match full[*cursor..].find(part).map(|rel| *cursor + rel) {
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
    }
}

enum MdRenderItem {
    Block {
        part: usize,
        start: usize,
        end: usize,
        excerpt: String,
        raw: String,
        keeps_lines: bool,
        gutter: bool,
    },
    Diagram {
        source: String,
        is_svg: bool,
    },
}

pub(super) struct MarkdownBodyArgs<'a> {
    pub(super) pane: &'a AgentRightPane,
    pub(super) sel: &'a ChatArtifact,
    pub(super) active_version: u32,
    pub(super) current: &'a str,
    pub(super) summary: Option<&'a str>,
    pub(super) is_unsaved: bool,
    pub(super) marks: AnnotationMarks,
    pub(super) on_selection: SelectionCaptureCallback,
    pub(super) p: &'a SagePalette,
}

pub(super) fn render_markdown_artifact_body(
    args: MarkdownBodyArgs<'_>,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let MarkdownBodyArgs {
        pane,
        sel,
        active_version,
        current,
        summary,
        is_unsaved,
        marks,
        on_selection,
        p,
    } = args;
    let text_id = &pane.reading.text_id;
    let scroll = pane.reading.scroll.clone();
    let toc_jump = pane.reading.toc_jump;
    let segments = (current.contains("```") || current.contains("<svg"))
        .then(|| split_mermaid_blocks(current))
        .filter(|segs| needs_segments(segs))
        .unwrap_or_else(|| vec![MarkdownSegment::Prose(current.to_owned())]);

    let mut parts: Vec<String> = Vec::new();
    let summary_part = summary.map(|s| {
        parts.push(s.to_owned());
        (0usize, s)
    });
    let mut items = Vec::new();
    let mut cursor = 0usize;
    for segment in segments {
        match segment {
            MarkdownSegment::Prose(md) => {
                let seg_start = segment_start_line(current, &mut cursor, &md);
                for block in split_markdown_blocks(&md) {
                    let part = parts.len();
                    parts.push(block.raw.clone());
                    items.push(MdRenderItem::Block {
                        part,
                        start: seg_start + block.start_line - 1,
                        end: seg_start + block.end_line - 1,
                        excerpt: block.excerpt,
                        raw: block.raw,
                        keeps_lines: false,
                        gutter: !is_unsaved,
                    });
                }
            }
            MarkdownSegment::Drawing(md) => {
                let seg_start = segment_start_line(current, &mut cursor, &md);
                let end = seg_start + md.split('\n').count().saturating_sub(1);
                let part = parts.len();
                let excerpt = clean_excerpt(md.lines().next().unwrap_or(&md));
                parts.push(md.clone());
                items.push(MdRenderItem::Block {
                    part,
                    start: seg_start,
                    end,
                    excerpt,
                    raw: md,
                    keeps_lines: true,
                    gutter: !is_unsaved,
                });
            }
            MarkdownSegment::Mermaid(source) => {
                items.push(MdRenderItem::Diagram {
                    source,
                    is_svg: false,
                });
            }
            MarkdownSegment::Svg(source) => {
                items.push(MdRenderItem::Diagram {
                    source,
                    is_svg: true,
                });
            }
        }
    }

    let parts_rc: Rc<[String]> = parts.into();
    let part_marks = marks_for_parts(&marks, &parts_rc);
    let wrap_sel = |part: usize| -> SelectionCaptureCallback {
        let (parts, report) = (Rc::clone(&parts_rc), on_selection.clone());
        Rc::new(move |mut cap, window, cx| {
            if let Some(c) = cap.as_mut() {
                let place = (part, c.occurrence.unwrap_or(0));
                let mut places = places_in_parts(&parts, &c.selected_text).into_iter();
                c.occurrence = places.position(|known| known == place);
            }
            report(cap, window, cx);
        })
    };
    let line_notes: Vec<(usize, String)> = if is_unsaved {
        Vec::new()
    } else {
        pane.artifact_annotations
            .store
            .open_notes_for(&sel.id)
            .into_iter()
            .filter_map(|n| match parse_structured_anchor(&n.anchor) {
                Some(StructuredArtifactAnchor::Line {
                    line,
                    is_old: false,
                }) => Some((line, n.id)),
                _ => None,
            })
            .collect()
    };
    let pane_ent = cx.entity().downgrade();
    let children = items.into_iter().enumerate().map(|(idx, item)| match item {
        MdRenderItem::Block {
            part,
            start,
            end,
            excerpt,
            raw,
            keeps_lines,
            gutter,
        } => {
            let local_jump = toc_jump
                .filter(|(t, _)| *t >= start && *t <= end)
                .map(|(t, n)| (t - start + 1, n));
            let md = SelectableMarkdown::new(
                format!("{text_id}-b{idx}"),
                raw,
                SelectionScope::ArtifactPane,
            )
            .reveal_in(scroll.clone())
            .jump_to_heading(local_jump)
            .on_selection_change(wrap_sel(part))
            .annotation_marks(part_marks[part].clone())
            .keep_lines(keeps_lines);
            if !gutter {
                return h_flex()
                    .w_full()
                    .min_w_0()
                    .items_start()
                    .ml(px(-12.0))
                    .child(div().w(px(38.0)).flex_shrink_0())
                    .child(div().flex_1().min_w_0().child(md))
                    .into_any_element();
            }
            let hits: Vec<&str> = line_notes
                .iter()
                .filter(|(ln, _)| *ln >= start && *ln <= end)
                .map(|(_, id)| id.as_str())
                .collect();
            let group = SharedString::from(format!("rp-md-blk-{}-{start}", sel.id));
            let gutter_el = render_markdown_gutter_col(MarkdownGutterRow {
                sel,
                active_version,
                start_line: start,
                excerpt,
                group: group.clone(),
                first_note_id: hits.first().map(|&id| id.to_owned()),
                note_count: hits.len(),
                pane_ent: pane_ent.clone(),
                p: *p,
            });
            h_flex()
                .w_full()
                .min_w_0()
                .items_start()
                .ml(px(-12.0))
                .group(group)
                .child(gutter_el)
                .child(div().flex_1().min_w_0().child(md))
                .into_any_element()
        }
        MdRenderItem::Diagram { source, is_svg } => {
            let tag = if is_svg { "s" } else { "m" };
            render_diagram_canvas(
                format!("{text_id}-{tag}{idx}"),
                &source,
                is_svg,
                &sel.title,
                pane.state.clone(),
                p,
            )
        }
    });
    let body = v_flex().w_full().gap(px(12.0)).children(children);
    let Some((sum_idx, summary)) = summary_part else {
        return body.into_any_element();
    };
    v_flex()
        .w_full()
        .gap(px(10.0))
        .child(render_selectable_summary(
            text_id,
            summary,
            scroll,
            part_marks[sum_idx].clone(),
            wrap_sel(sum_idx),
            p,
        ))
        .child(body)
        .into_any_element()
}
