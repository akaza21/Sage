//! Persistent inline annotation marks for `SelectableMarkdown` (`PR-06c`).
//!
//! Every open annotation's quote is painted with a subtle Blue `RangeHighlight` over the rendered
//! text. Where the quote sits in plain prose of the Markdown source it is also wrapped in a
//! `sage-annotation:<n>` link, so hovering the mark shows the comment card and clicking it focuses
//! the comment in its Comments drawer. Quotes inside code, links, HTML, or across lines keep the
//! highlight only.

use std::ops::Range;
use std::sync::Arc;

use gpui::{
    AnyView, App, Entity, FontWeight, Hsla, InteractiveElement as _, ParentElement as _,
    SharedString, Styled as _, Window, div, hsla, px,
};
use gpui_component::text::{RangeHighlight, RenderedText, TextViewState};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, v_flex};

/// URL scheme of the link that wraps a linkable annotation quote.
pub const ANNOTATION_MARK_SCHEME: &str = "sage-annotation:";
const MAX_LINKED_QUOTE_BYTES: usize = 400;

/// Explicit tooltip footer behavior for an inline Blue highlight mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AnnotationMarkKind {
    #[default]
    ArtifactComment,
    TranscriptCitation,
    PendingHighlight,
}

/// Stable block key scoping transcript Blue marks and selection dedupe to one message segment.
pub fn transcript_block_key(item_id: &str, seg_idx: usize) -> String {
    if seg_idx == 0 {
        item_id.to_owned()
    } else {
        format!("{item_id}#s{seg_idx}")
    }
}

/// One open annotation to mark inside a Markdown view.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AnnotationMark {
    pub id: String,
    pub quote: String,
    pub comment: String,
    /// Author and status line, e.g. `"You · Open · v2"`.
    pub meta: String,
    /// Zero-based occurrence index of `quote` in the Markdown source/rendered text.
    pub occurrence: usize,
    pub kind: AnnotationMarkKind,
}

/// Formats an artifact selection anchor, encoding 1-based `#N` when `occurrence > 0`.
pub fn format_selection_anchor(version: u32, occurrence: usize) -> String {
    let v = version.max(1);
    if occurrence == 0 {
        format!("Selection · v{v}")
    } else {
        format!("Selection · v{v} · #{}", occurrence + 1)
    }
}

/// Parses a zero-based occurrence index from an anchor label (`"… · #2"` -> `1`, default `0`).
pub fn occurrence_from_anchor(anchor: &str) -> usize {
    anchor
        .rsplit("· #")
        .next()
        .filter(|tail| tail.len() < anchor.len())
        .and_then(|n| n.trim().parse::<usize>().ok()?.checked_sub(1))
        .unwrap_or(0)
}

/// Zero-based occurrence index of `quote` at `range_start` inside `source` (which may already
/// contain `[quote](sage-annotation:<n>)` mark links). Unwraps existing mark links first and
/// counts in the same plain-prose domain that [`link_annotation_marks`] uses.
pub fn occurrence_index_for_range(source: &str, quote: &str, range_start: usize) -> usize {
    let needle = quote.trim();
    if needle.is_empty() {
        return 0;
    }
    let mut end = range_start.min(source.len());
    while end > 0 && !source.is_char_boundary(end) {
        end -= 1;
    }
    let (raw, raw_start) = unwrap_mark_links(source, end);
    if linkable_quote(needle) {
        prose_match_positions(&raw, needle)
            .into_iter()
            .filter(|&pos| pos < raw_start)
            .count()
    } else {
        raw[..raw_start].match_indices(needle).count()
    }
}

/// Counts plain-prose occurrences of `quote` in `source` (same domain as [`link_annotation_marks`]).
pub fn count_prose_matches(source: &str, quote: &str) -> usize {
    let needle = quote.trim();
    if needle.is_empty() {
        return 0;
    }
    if linkable_quote(needle) {
        prose_match_positions(source, needle).len()
    } else {
        source.match_indices(needle).count()
    }
}

/// Unwraps `[text](sage-annotation:<n>)` links back to plain `text` in a single O(N) pass
/// while remapping `offset` to the corresponding byte offset in the unwrapped string.
fn unwrap_mark_links(source: &str, offset: usize) -> (String, usize) {
    const MID_TAG: &str = "](sage-annotation:";
    if !source.contains(MID_TAG) {
        return (source.to_owned(), offset);
    }
    let mut out = String::with_capacity(source.len());
    let mut cursor = 0;
    let mut mapped = None;
    let push_raw = |out: &mut String, mapped: &mut Option<usize>, seg_start: usize, seg: &str| {
        let seg_end = seg_start + seg.len();
        if mapped.is_none() && offset >= seg_start && offset <= seg_end {
            *mapped = Some(out.len() + (offset - seg_start));
        }
        out.push_str(seg);
    };
    while let Some(mid_rel) = source[cursor..].find(MID_TAG) {
        let mid = cursor + mid_rel;
        let url_start = mid + 2;
        let open_pos = source[cursor..mid]
            .rfind(['[', ']', '\n'])
            .map(|rel| cursor + rel)
            .filter(|&p| source.as_bytes()[p] == b'[');
        let close_pos = source[url_start..]
            .find([')', '\n'])
            .map(|rel| url_start + rel)
            .filter(|&p| source.as_bytes()[p] == b')');
        if let (Some(open), Some(close)) = (open_pos, close_pos) {
            push_raw(&mut out, &mut mapped, cursor, &source[cursor..open]);
            let text_start = open + 1;
            let link_end = close + 1;
            if mapped.is_none() && offset >= open && offset <= link_end {
                let delta = offset.saturating_sub(text_start).min(mid - text_start);
                mapped = Some(out.len() + delta);
            }
            out.push_str(&source[text_start..mid]);
            cursor = link_end;
        } else {
            let next = mid + MID_TAG.len();
            push_raw(&mut out, &mut mapped, cursor, &source[cursor..next]);
            cursor = next;
        }
    }
    push_raw(&mut out, &mut mapped, cursor, &source[cursor..]);
    let pos = mapped.unwrap_or(out.len());
    (out, pos)
}

/// Filters and remaps `marks` for one prose segment in a Mermaid/SVG-split Markdown body.
pub fn slice_marks_for_segment(
    marks: &AnnotationMarks,
    segment: &str,
    prior_prose: &str,
) -> AnnotationMarks {
    let mut seen: Vec<usize> = marks
        .marks
        .iter()
        .map(|m| count_prose_matches(prior_prose, &m.quote))
        .collect();
    slice_marks_for_segment_with_counts(marks, segment, &mut seen)
}

/// Incremental O(marks * segment) segment slicer avoiding repeated scans of prior segments.
pub(crate) fn slice_marks_for_segment_with_counts(
    marks: &AnnotationMarks,
    segment: &str,
    seen_before: &mut [usize],
) -> AnnotationMarks {
    let mut local = Vec::new();
    for (mark, seen) in marks.marks.iter().zip(seen_before.iter_mut()) {
        let in_seg = count_prose_matches(segment, &mark.quote);
        if mark.occurrence >= *seen && mark.occurrence < *seen + in_seg {
            let mut m = mark.clone();
            m.occurrence -= *seen;
            local.push(m);
        }
        *seen += in_seg;
    }
    AnnotationMarks {
        marks: Arc::new(local),
        on_click: Arc::clone(&marks.on_click),
    }
}

/// Called with the annotation id when its mark is clicked.
pub type AnnotationMarkClick = Arc<dyn Fn(&str, &mut Window, &mut App) + Send + Sync>;

/// Marks plus their click handler, shared with `TextView` link hooks.
#[derive(Clone)]
pub struct AnnotationMarks {
    pub marks: Arc<Vec<AnnotationMark>>,
    pub on_click: AnnotationMarkClick,
}

/// Wraps each mark's target linkable quote occurrence in `[quote](sage-annotation:<index>)`.
pub fn link_annotation_marks(source: &str, marks: &[AnnotationMark]) -> String {
    link_annotation_marks_with_spans(source, marks).0
}

/// Wraps linkable quotes and returns each mark's exact byte range in the linked Markdown source.
pub fn link_annotation_marks_with_spans(
    source: &str,
    marks: &[AnnotationMark],
) -> (String, Vec<Option<Range<usize>>>) {
    let mut edits: Vec<(Range<usize>, usize)> = Vec::new();
    for (idx, mark) in marks.iter().enumerate() {
        let quote = mark.quote.trim();
        let Some(start) = linkable_quote(quote)
            .then(|| {
                prose_match_positions(source, quote)
                    .into_iter()
                    .nth(mark.occurrence)
            })
            .flatten()
        else {
            continue;
        };
        let range = start..start + quote.len();
        if edits
            .iter()
            .all(|(r, _)| range.end <= r.start || range.start >= r.end)
        {
            edits.push((range, idx));
        }
    }
    let mut spans = vec![None; marks.len()];
    if edits.is_empty() {
        return (source.to_owned(), spans);
    }
    edits.sort_by_key(|(r, _)| r.start);
    let mut out = String::with_capacity(source.len() + edits.len() * 24);
    let mut cursor = 0;
    for (range, idx) in edits {
        out.push_str(&source[cursor..range.start]);
        let link_start = out.len();
        let quote = &source[range.clone()];
        out.push('[');
        out.push_str(quote);
        out.push_str("](");
        out.push_str(ANNOTATION_MARK_SCHEME);
        out.push_str(&idx.to_string());
        out.push(')');
        spans[idx] = Some(link_start..out.len());
        cursor = range.end;
    }
    out.push_str(&source[cursor..]);
    (out, spans)
}

/// Byte ranges of each mark's target occurrence in `rendered`, skipping overlaps.
pub fn annotation_mark_ranges(rendered: &str, marks: &[AnnotationMark]) -> Vec<Range<usize>> {
    resolve_highlight_ranges(rendered, None, marks, &[])
}

fn resolve_highlight_ranges(
    rendered_str: &str,
    rendered_text: Option<&RenderedText>,
    marks: &[AnnotationMark],
    linked_spans: &[Option<Range<usize>>],
) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for (idx, mark) in marks.iter().enumerate() {
        let range = linked_spans
            .get(idx)
            .and_then(|s| s.as_ref())
            .and_then(|src| rendered_text?.range_for_source(src.clone()))
            .or_else(|| {
                let quote = mark.quote.trim();
                (!quote.is_empty())
                    .then(|| rendered_str.match_indices(quote).nth(mark.occurrence))
                    .flatten()
                    .map(|(start, _)| start..start + quote.len())
            });
        let Some(range) = range else {
            continue;
        };
        if ranges
            .iter()
            .all(|r| range.end <= r.start || range.start >= r.end)
        {
            ranges.push(range);
        }
    }
    ranges.sort_by_key(|r| r.start);
    ranges
}

/// Index of the mark a `sage-annotation:<n>` link points at.
pub fn mark_index_from_url(url: &str) -> Option<usize> {
    url.strip_prefix(ANNOTATION_MARK_SCHEME)?.parse().ok()
}

fn linkable_quote(quote: &str) -> bool {
    !quote.is_empty()
        && quote.len() <= MAX_LINKED_QUOTE_BYTES
        && !quote.contains(|c| "\n\r[]()`<>\\|".contains(c))
}

/// Byte offsets of every plain-prose occurrence of `quote`: outside fences, indented code, HTML
/// lines, and unclosed backticks, brackets, parentheses, or angle brackets on its line.
fn prose_match_positions(source: &str, quote: &str) -> Vec<usize> {
    let mut in_fence = false;
    let mut offset = 0;
    let mut positions = Vec::new();
    for line in source.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence
            || line.starts_with("    ")
            || line.starts_with('\t')
            || trimmed.starts_with('<')
        {
            continue;
        }
        let balanced = |prefix: &str| {
            let n = |c| prefix.matches(c).count();
            n('`') % 2 == 0 && n('[') == n(']') && n('(') == n(')') && n('<') == n('>')
        };
        for (pos, _) in line
            .match_indices(quote)
            .filter(|(pos, _)| balanced(&line[..*pos]))
        {
            positions.push(start + pos);
        }
    }
    positions
}

/// Owner invariant (DOMINO-RULES §5): marks are a crisp Blue tint, `#4B8CE6` on Dark and
/// `#2563EB` on Light, never amber or green.
fn mark_background(is_dark: bool) -> Hsla {
    if is_dark {
        hsla(214.0 / 360.0, 0.78, 0.60, 0.24)
    } else {
        hsla(221.0 / 360.0, 0.83, 0.53, 0.18)
    }
}

/// Paints the marks over `tv_state`'s rendered text, re-applying only when the parsed text,
/// the marks, or the theme change.
pub(crate) fn sync_annotation_mark_highlights(
    view_id: &gpui::ElementId,
    tv_state: &Entity<TextViewState>,
    marks: &[AnnotationMark],
    linked_spans: &[Option<Range<usize>>],
    window: &mut Window,
    cx: &mut App,
) {
    let is_dark = cx.theme().is_dark();
    let key = SharedString::from(format!("smd-marks/{view_id}"));
    let applied = window.use_keyed_state(key, cx, |_, _| {
        None::<(RenderedText, Vec<(String, usize)>, bool)>
    });
    let rendered = tv_state.read(cx).rendered_text();
    let quotes: Vec<(String, usize)> = marks
        .iter()
        .map(|m| (m.quote.clone(), m.occurrence))
        .collect();
    let next = (rendered, quotes, is_dark);
    if applied.read(cx).as_ref() == Some(&next) {
        return;
    }
    let ranges = resolve_highlight_ranges(next.0.as_str(), Some(&next.0), marks, linked_spans);
    let bg = mark_background(is_dark);
    tv_state.update(cx, |s, cx| {
        let painted = !ranges.is_empty()
            && s.set_range_highlights(ranges.into_iter().map(|r| RangeHighlight::new(r, bg)), cx)
                .is_ok();
        if !painted {
            s.clear_range_highlights(cx);
        }
    });
    applied.update(cx, |a, _| *a = Some(next));
}

/// Fast-path cleaner when a Markdown block has 0 marks: avoids `rendered_text()` scans on
/// steady-state streaming renders and clears range highlights once after a mark is removed.
pub(crate) fn clear_annotation_mark_highlights_if_set(
    view_id: &gpui::ElementId,
    tv_state: &Entity<TextViewState>,
    window: &mut Window,
    cx: &mut App,
) {
    let key = SharedString::from(format!("smd-marks/{view_id}"));
    let applied = window.use_keyed_state(key, cx, |_, _| {
        None::<(RenderedText, Vec<(String, usize)>, bool)>
    });
    if applied.read(cx).is_none() {
        return;
    }
    tv_state.update(cx, |s, cx| s.clear_range_highlights(cx));
    applied.update(cx, |a, _| *a = None);
}

/// Hover card for a mark link: comment text above its author/status line. Reads from `live_marks`
/// on each paint so `TextView`'s URL-cached tooltip reflects in-place comment edits immediately.
pub(crate) fn mark_tooltip(
    url: &SharedString,
    live_marks: &Entity<Arc<Vec<AnnotationMark>>>,
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    let Some(idx) = mark_index_from_url(url) else {
        return Tooltip::new(url.clone()).build(window, cx);
    };
    let live_marks = live_marks.clone();
    Tooltip::element(move |_, cx| {
        let muted = cx.theme().muted_foreground;
        let mark = live_marks.read(cx).get(idx).cloned();
        let (comment, meta) = mark.map_or_else(
            || (String::new(), String::new()),
            |m| {
                let footer = match m.kind {
                    AnnotationMarkKind::ArtifactComment => {
                        format!("{} · Click to open in Comments", m.meta)
                    }
                    AnnotationMarkKind::TranscriptCitation => {
                        format!("{} · Click to edit", m.meta)
                    }
                    AnnotationMarkKind::PendingHighlight => m.meta,
                };
                (m.comment, footer)
            },
        );
        v_flex()
            .debug_selector(|| "annotation-mark-tooltip".into())
            .max_w(px(240.0))
            .gap(px(3.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .whitespace_normal()
                    .child(comment),
            )
            .child(div().text_size(px(10.5)).text_color(muted).child(meta))
    })
    .build(window, cx)
}
