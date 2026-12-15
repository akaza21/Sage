//! Segmented Markdown + inline Mermaid/SVG renderer and raw `<svg>` prose splitter.

use gpui::{
    AnyElement, Entity, IntoElement, ParentElement, ScrollHandle, SharedString, Styled, div,
    prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};

use super::canvas::{render_mermaid_card, render_svg_card};
use super::card::copy_toast;
use super::{MAX_DIAGRAMS_PER_MESSAGE, MarkdownSegment};
use crate::agent::chat_pane::selectable_md::{SelectableMarkdown, SelectionScope};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

/// Returns `true` when `segments` contain at least one Mermaid or SVG diagram block.
pub fn has_mermaid_blocks(segments: &[MarkdownSegment]) -> bool {
    segments
        .iter()
        .any(|s| matches!(s, MarkdownSegment::Mermaid(_) | MarkdownSegment::Svg(_)))
}

/// Splits Markdown around fenced ```` ```mermaid ````, ```` ```svg ````, and standalone raw
/// `<svg ...>...</svg>` blocks (capped at 8). Code fences in other languages stay untouched prose.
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
            if is_close(trimmed, fch, flen) {
                push_or_merge_prose(&mut segments, fence_buf);
            } else {
                outer_fence = Some((fch, flen, fence_buf));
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

const SECTION_SPLIT_MIN_BYTES: usize = 1200;
const SECTION_SPLIT_TARGET_BYTES: usize = 800;
const MAX_TRANSCRIPT_SEGMENTS: usize = 64;

fn is_atx_heading_line(trimmed: &str) -> bool {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ')
}

fn has_reference_link_definitions(markdown: &str) -> bool {
    markdown.lines().any(|line| {
        let t = line.trim_start();
        t.starts_with('[')
            && t.find("]:").is_some_and(|i| {
                i > 1 && t.as_bytes().get(i + 2).is_none_or(u8::is_ascii_whitespace)
            })
    })
}

fn split_prose_into_anchor_chunks(prose: &str, max_chunks: usize) -> Vec<String> {
    if prose.len() <= SECTION_SPLIT_MIN_BYTES
        || max_chunks <= 1
        || has_reference_link_definitions(prose)
    {
        return vec![prose.to_owned()];
    }
    let mut chunks = Vec::new();
    let mut cur = String::new();
    let mut fence: Option<(char, usize)> = None;
    let mut prev_blank = false;
    let mut prev_list_or_table = false;
    for raw_line in prose.split_inclusive('\n') {
        let trimmed = raw_line.trim();
        if let Some((fch, flen)) = fence {
            cur.push_str(raw_line);
            if trimmed.len() >= flen && trimmed.chars().all(|c| c == fch) {
                fence = None;
            }
            prev_blank = false;
            prev_list_or_table = false;
            continue;
        }
        if let Some((fch, flen, _)) = parse_opening_fence(trimmed) {
            fence = Some((fch, flen));
            cur.push_str(raw_line);
            prev_blank = false;
            prev_list_or_table = false;
            continue;
        }
        let is_heading = is_atx_heading_line(trimmed);
        let is_list_or_quote = trimmed.starts_with("- ")
            || trimmed.starts_with("* ")
            || trimmed.starts_with("+ ")
            || trimmed.starts_with("> ")
            || trimmed.starts_with('|')
            || trimmed
                .split_once(". ")
                .is_some_and(|(num, _)| !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()));
        let can_split = chunks.len() + 1 < max_chunks && !cur.trim().is_empty();
        if can_split
            && (is_heading
                || (prev_blank
                    && !trimmed.is_empty()
                    && !prev_list_or_table
                    && !is_list_or_quote
                    && cur.len() >= SECTION_SPLIT_TARGET_BYTES))
        {
            chunks.push(std::mem::take(&mut cur));
        }
        cur.push_str(raw_line);
        prev_blank = trimmed.is_empty();
        if !prev_blank {
            prev_list_or_table = is_list_or_quote;
        }
    }
    if !cur.trim().is_empty() {
        chunks.push(cur);
    }
    if chunks.is_empty() {
        vec![prose.to_owned()]
    } else {
        chunks
    }
}

/// Splits transcript Markdown around Mermaid/SVG blocks and subdivides long prose (`> 1.2 KiB`)
/// on top-level ATX headings and paragraph boundaries (outside code fences/tables/lists) so every
/// section has its own layout anchor for width reflow (`U2`) and synchronous `< 4 KiB` rendering.
pub fn split_transcript_markdown_segments(markdown: &str) -> Vec<MarkdownSegment> {
    let base = split_mermaid_blocks(markdown);
    if markdown.len() <= SECTION_SPLIT_MIN_BYTES {
        return base;
    }
    let mut out = Vec::with_capacity(base.len());
    for seg in base {
        let remaining = MAX_TRANSCRIPT_SEGMENTS.saturating_sub(out.len());
        match seg {
            MarkdownSegment::Prose(prose) if remaining > 1 => {
                for chunk in split_prose_into_anchor_chunks(&prose, remaining) {
                    out.push(MarkdownSegment::Prose(chunk));
                }
            }
            other => out.push(other),
        }
    }
    out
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

    for (idx, seg) in segments.into_iter().enumerate() {
        let child = match seg {
            MarkdownSegment::Prose(md) => {
                let id = SharedString::from(format!("{id_prefix}-p{idx}"));
                let mut md_el = SelectableMarkdown::new(id, md, scope).state(state.clone());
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
                }
                let d = div().w_full().text_size(px(14.0)).line_height(px(23.0));
                d.text_color(p.text_body).child(md_el).into_any_element()
            }
            MarkdownSegment::Mermaid(src) => {
                render_mermaid_card(format!("{id_prefix}-m{idx}"), &src, state.clone(), p)
            }
            MarkdownSegment::Svg(src) => {
                render_svg_card(format!("{id_prefix}-s{idx}"), &src, state.clone(), p)
            }
        };
        body = body.child(child);
    }

    let mut wrap = v_flex().w_full().gap(px(6.0)).child(body);
    if let Some(full_text) = copy_source {
        let st_copy = state;
        let cid = SharedString::from(format!("{id_prefix}-copy-all"));
        let btn = Button::new(cid).icon(IconName::Copy).ghost();
        let btn = btn.xsmall().compact().tooltip("Copy response");
        let copy = btn.on_click(move |_, _, cx| {
            copy_toast(full_text.clone(), "Copied response", st_copy.clone(), cx);
        });
        wrap = wrap.child(h_flex().gap(px(6.0)).items_center().child(copy));
    }
    wrap.into_any_element()
}
