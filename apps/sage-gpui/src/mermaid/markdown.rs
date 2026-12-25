//! Segmented Markdown + inline Mermaid/SVG renderer and raw `<svg>` prose splitter.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, Bounds, Entity, IntoElement, ParentElement, Pixels, ScrollHandle, SharedString,
    Styled, div, prelude::*, px,
};
use gpui_component::{IconName, h_flex, v_flex};

use super::canvas::{render_mermaid_card, render_svg_card};
use super::{MAX_DIAGRAMS_PER_MESSAGE, MarkdownSegment};
use crate::agent::chat_pane::selectable_md::{SelectableMarkdown, SelectionScope};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;
use crate::ui::copy_and_toast;
use crate::ui::ghost_icon_button;

fn is_drawn_line(line: &str) -> bool {
    let line = line.trim();
    let framed = |edge: char| line.len() > 2 && line.starts_with(edge) && line.ends_with(edge);
    framed('|')
        || (framed('+') && line.contains("--"))
        || line.chars().any(|c| ('\u{2500}'..='\u{259f}').contains(&c))
}

/// Whether wrapping `code` would break a picture made of characters.
pub(crate) fn is_text_drawing(code: &str) -> bool {
    let drawn = code.lines().filter(|line| is_drawn_line(line)).count();
    drawn > 1 || drawn == 1 && code.lines().count() == 1
}

/// Fast zero-allocation pre-check before running `split_mermaid_blocks` (`X5`).
pub fn may_contain_diagram(markdown: &str) -> bool {
    markdown.contains("```")
        || markdown
            .as_bytes()
            .windows(4)
            .any(|w| w.eq_ignore_ascii_case(b"<svg"))
}

/// Returns `true` when a segment needs its own element beside the prose.
pub fn needs_segments(segments: &[MarkdownSegment]) -> bool {
    segments
        .iter()
        .any(|s| !matches!(s, MarkdownSegment::Prose(_)))
}

/// Splits Markdown around fenced ```` ```mermaid ````, ```` ```svg ````, and standalone raw
/// `<svg ...>...</svg>` blocks (capped at 8). Text drawings in unindented fences stand alone; other
/// code fences stay untouched prose.
pub fn split_mermaid_blocks(markdown: &str) -> Vec<MarkdownSegment> {
    let (mut segments, mut prose, mut diagrams) = (Vec::new(), String::new(), 0usize);
    let mut outer_fence: Option<(char, usize, String)> = None;
    let mut in_diagram: Option<(bool, usize, String, String)> = None;
    let is_close = |t: &str, ch: char, min: usize| t.len() >= min && t.chars().all(|c| c == ch);

    for raw_line in markdown.split_inclusive('\n') {
        let trimmed = raw_line.trim();
        if let Some((is_svg, flen, open_line, mut buf)) = in_diagram.take() {
            if is_close(trimmed, '`', flen) {
                push_prose_with_raw_svgs(&mut prose, &mut segments, &mut diagrams);
                segments.push(if is_svg {
                    MarkdownSegment::Svg(buf)
                } else {
                    MarkdownSegment::Mermaid(buf)
                });
                diagrams += 1;
            } else {
                buf.push_str(raw_line);
                in_diagram = Some((is_svg, flen, open_line, buf));
            }
            continue;
        }
        if let Some((fch, flen, mut fence_buf)) = outer_fence.take() {
            fence_buf.push_str(raw_line);
            if !is_close(trimmed, fch, flen) {
                outer_fence = Some((fch, flen, fence_buf));
            } else if fence_buf.starts_with(fch) && is_text_drawing(&fence_buf) {
                segments.push(MarkdownSegment::Drawing(fence_buf));
            } else {
                push_or_merge_prose(&mut segments, fence_buf);
            }
            continue;
        }
        if let Some((fch, flen, info)) = parse_opening_fence(trimmed) {
            let lang = info.split_whitespace().next().unwrap_or("");
            if fch == '`'
                && diagrams < MAX_DIAGRAMS_PER_MESSAGE
                && (lang.eq_ignore_ascii_case("mermaid") || lang.eq_ignore_ascii_case("svg"))
            {
                in_diagram = Some((
                    lang.eq_ignore_ascii_case("svg"),
                    flen,
                    raw_line.to_owned(),
                    String::new(),
                ));
                continue;
            }
            push_prose_with_raw_svgs(&mut prose, &mut segments, &mut diagrams);
            outer_fence = Some((fch, flen, raw_line.to_owned()));
            continue;
        }
        prose.push_str(raw_line);
    }
    if !prose.is_empty() {
        let before_len = segments.len();
        let had_non_ws = !prose.trim().is_empty();
        push_prose_with_raw_svgs(&mut prose, &mut segments, &mut diagrams);
        if !had_non_ws && segments.len() == before_len && segments.is_empty() {
            segments.push(MarkdownSegment::Prose(prose));
        }
    }
    if let Some((_, _, fence_buf)) = outer_fence {
        push_or_merge_prose(&mut segments, fence_buf);
    }
    if let Some((_, _, open_line, buf)) = in_diagram {
        let mut unclosed = open_line;
        unclosed.push_str(&buf);
        push_or_merge_prose(&mut segments, unclosed);
    }
    segments
}

fn push_or_merge_prose(segments: &mut Vec<MarkdownSegment>, text: String) {
    if let Some(MarkdownSegment::Prose(prev)) = segments.last_mut() {
        prev.push_str(&text);
    } else if !text.is_empty() {
        segments.push(MarkdownSegment::Prose(text));
    }
}

fn parse_opening_fence(trimmed: &str) -> Option<(char, usize, &str)> {
    let first = trimmed.chars().next().filter(|&c| c == '`' || c == '~')?;
    let count = trimmed.chars().take_while(|&c| c == first).count();
    let rest = (count >= 3).then(|| trimmed[count..].trim())?;
    (first != '`' || !rest.contains('`')).then_some((first, count, rest))
}

/// Splits standalone `<svg ...>...</svg>` blocks out of unfenced prose while respecting
/// `MAX_DIAGRAMS_PER_MESSAGE`. Unclosed `<svg` or inline fragments stay prose.
fn push_prose_with_raw_svgs(
    prose: &mut String,
    segments: &mut Vec<MarkdownSegment>,
    diagrams: &mut usize,
) {
    let text = std::mem::take(prose);
    if text.trim().is_empty() {
        return;
    }
    if *diagrams >= MAX_DIAGRAMS_PER_MESSAGE || !text.to_ascii_lowercase().contains("<svg") {
        segments.push(MarkdownSegment::Prose(text));
        return;
    }
    let mut pos = 0usize;
    while pos < text.len() && *diagrams < MAX_DIAGRAMS_PER_MESSAGE {
        let lower_rem = text[pos..].to_ascii_lowercase();
        let Some(rel_open) = find_svg_tag_start(&lower_rem) else {
            break;
        };
        let open_start = pos + rel_open;
        let close_rem = text[open_start..].to_ascii_lowercase();
        let Some(rel_close) = close_rem.find("</svg>") else {
            break;
        };
        let close_end = open_start + rel_close + "</svg>".len();
        let before = &text[pos..open_start];
        if !before.trim().is_empty() {
            segments.push(MarkdownSegment::Prose(before.to_owned()));
        }
        segments.push(MarkdownSegment::Svg(text[open_start..close_end].to_owned()));
        *diagrams += 1;
        pos = close_end;
    }
    let tail = &text[pos..];
    if !tail.trim().is_empty() {
        segments.push(MarkdownSegment::Prose(tail.to_owned()));
    }
}

fn find_svg_tag_start(lower: &str) -> Option<usize> {
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find("<svg") {
        let start = pos + rel;
        let after = start + 4;
        let boundary = lower
            .as_bytes()
            .get(after)
            .is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/'));
        let not_in_backtick = start == 0 || lower.as_bytes()[start - 1] != b'`';
        if boundary && not_in_backtick {
            return Some(start);
        }
        pos = after;
    }
    None
}

pub type JumpAnchorSlot = Rc<Cell<Option<Bounds<Pixels>>>>;

/// Optional Find-in-chat binding for Mermaid-segmented transcript messages (`S-62`).
pub struct SegmentedFindCtx<'a> {
    pub item_id: &'a str,
    pub is_match: bool,
    pub is_active: bool,
    pub query: Option<&'a str>,
    pub active_seg: Option<usize>,
    pub active_occurrence: Option<usize>,
    pub jump_nonce: u64,
    pub scroll_handle: ScrollHandle,
    pub jump_anchor: Option<(&'a str, JumpAnchorSlot)>,
    pub annotation_marks: Option<&'a crate::agent::annotations::ScopedAnnotationMarks>,
}

/// Renders segmented Markdown prose + inline interactive Mermaid/SVG `DiagramCanvas` cards.
pub fn render_markdown_with_mermaid(
    id_prefix: &str,
    segments: Vec<MarkdownSegment>,
    copy_source: Option<String>,
    find_ctx: Option<SegmentedFindCtx<'_>>,
    scope: SelectionScope,
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    let is_match = find_ctx.as_ref().is_some_and(|f| f.is_match);
    let is_active = find_ctx.as_ref().is_some_and(|f| f.is_active);
    let body = v_flex().w_full().gap(px(10.0)).when(is_match, |d| {
        let d = d.px(px(10.0)).py(px(8.0)).rounded(px(10.0));
        d.border_color(p.accent)
    });
    let body = body.when(is_active, |d| d.border_2());
    let mut body = body.when(is_match && !is_active, |d| d.border_1());

    let mut diag_idx = 0usize;
    for (idx, seg) in segments.into_iter().enumerate() {
        let keeps_lines = matches!(seg, MarkdownSegment::Drawing(_));
        let child = match seg {
            MarkdownSegment::Prose(md) | MarkdownSegment::Drawing(md) => {
                let id = SharedString::from(format!("{id_prefix}-p{idx}"));
                let mut md_el = SelectableMarkdown::new(id, md, scope)
                    .state(state.clone())
                    .keep_lines(keeps_lines);
                if let Some(ref fctx) = find_ctx {
                    md_el = md_el
                        .find_item(fctx.item_id.to_owned(), idx)
                        .find_highlight(
                            fctx.query.map(|q| SharedString::from(q.to_owned())),
                            fctx.active_occurrence
                                .filter(|_| fctx.active_seg == Some(idx)),
                        )
                        .find_jump_nonce(fctx.jump_nonce)
                        .reveal_in(fctx.scroll_handle.clone());
                    if let Some(marks) = fctx
                        .annotation_marks
                        .and_then(|scoped| scoped.for_block(fctx.item_id, idx))
                    {
                        md_el = md_el.annotation_marks(marks.clone());
                    }
                }
                let d = div().w_full().text_size(px(14.0)).line_height(px(23.0));
                d.text_color(p.text_body).child(md_el).into_any_element()
            }
            MarkdownSegment::Mermaid(src) => {
                let this_idx = diag_idx;
                diag_idx += 1;
                let card =
                    render_mermaid_card(format!("{id_prefix}-m{idx}"), &src, state.clone(), p);
                if let Some(ref fctx) = find_ctx {
                    let anchor_id = format!("{}-mmd-{this_idx}", fctx.item_id);
                    let dbg = format!("diag-anchor-{anchor_id}");
                    let mut wrap = div()
                        .relative()
                        .w_full()
                        .debug_selector(move || dbg.clone());
                    if let Some((want_id, ref cell)) = fctx.jump_anchor
                        && want_id == anchor_id
                    {
                        wrap = wrap.child(crate::popover::bounds_tracker(cell.clone()));
                    }
                    wrap.child(card).into_any_element()
                } else {
                    card
                }
            }
            MarkdownSegment::Svg(src) => {
                let this_idx = diag_idx;
                diag_idx += 1;
                let card = render_svg_card(format!("{id_prefix}-s{idx}"), &src, state.clone(), p);
                if let Some(ref fctx) = find_ctx {
                    let anchor_id = format!("{}-svg-{this_idx}", fctx.item_id);
                    let dbg = format!("diag-anchor-{anchor_id}");
                    let mut wrap = div()
                        .relative()
                        .w_full()
                        .debug_selector(move || dbg.clone());
                    if let Some((want_id, ref cell)) = fctx.jump_anchor
                        && want_id == anchor_id
                    {
                        wrap = wrap.child(crate::popover::bounds_tracker(cell.clone()));
                    }
                    wrap.child(card).into_any_element()
                } else {
                    card
                }
            }
        };
        body = body.child(child);
    }

    let mut wrap = v_flex().w_full().gap(px(6.0)).child(body);
    if let Some(full_text) = copy_source {
        let st_copy = state;
        let cid = SharedString::from(format!("{id_prefix}-copy-all"));
        let copy =
            ghost_icon_button(cid, IconName::Copy, "Copy response").on_click(move |_, _, cx| {
                copy_and_toast(&st_copy, full_text.clone(), "Copied response", cx);
            });
        wrap = wrap.child(h_flex().gap(px(6.0)).items_center().child(copy));
    }
    wrap.into_any_element()
}
