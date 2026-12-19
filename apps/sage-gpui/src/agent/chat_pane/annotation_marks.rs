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
/// contain `](sage-annotation:<n>)` mark links; URL tails are ignored while counting).
pub fn occurrence_index_for_range(source: &str, quote: &str, range_start: usize) -> usize {
    let needle = quote.trim();
    if needle.is_empty() {
        return 0;
    }
    let mut end = range_start.min(source.len());
    while end > 0 && !source.is_char_boundary(end) {
        end -= 1;
    }
    let prefix = &source[..end];
    if !prefix.contains(ANNOTATION_MARK_SCHEME) {
        return prefix.match_indices(needle).count();
    }
    let mut cleaned = String::with_capacity(prefix.len());
    let mut rest = prefix;
    while let Some(pos) = rest.find("](sage-annotation:") {
        cleaned.push_str(&rest[..pos]);
        let after = &rest[pos + 2..];
        rest = after.find(')').map_or("", |close| &after[close + 1..]);
    }
    cleaned.push_str(rest);
    cleaned.match_indices(needle).count()
}

/// Filters and remaps `marks` for one prose segment in a Mermaid/SVG-split Markdown body.
pub fn slice_marks_for_segment(
    marks: &AnnotationMarks,
    segment: &str,
    prior_prose: &str,
) -> AnnotationMarks {
    let local = marks
        .marks
        .iter()
        .filter_map(|mark| {
            let needle = mark.quote.trim();
            if needle.is_empty() {
                return None;
            }
            let before = prior_prose.match_indices(needle).count();
            let in_seg = segment.match_indices(needle).count();
            (mark.occurrence >= before && mark.occurrence < before + in_seg).then(|| {
                let mut m = mark.clone();
                m.occurrence -= before;
                m
            })
        })
        .collect();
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
    let mut edits: Vec<(Range<usize>, usize)> = Vec::new();
    for (idx, mark) in marks.iter().enumerate() {
        let quote = mark.quote.trim();
        let Some(start) = linkable_quote(quote)
            .then(|| find_in_prose_nth(source, quote, mark.occurrence))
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
    if edits.is_empty() {
        return source.to_owned();
    }
    edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
    let mut out = source.to_owned();
    for (range, idx) in edits {
        let quote = &source[range.clone()];
        let link = format!("[{quote}]({ANNOTATION_MARK_SCHEME}{idx})");
        out.replace_range(range, &link);
    }
    out
}

/// Byte ranges of each mark's target occurrence in `rendered`, skipping overlaps.
pub fn annotation_mark_ranges(rendered: &str, marks: &[AnnotationMark]) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for mark in marks {
        let quote = mark.quote.trim();
        let Some((start, _)) = (!quote.is_empty())
            .then(|| rendered.match_indices(quote).nth(mark.occurrence))
            .flatten()
        else {
            continue;
        };
        let range = start..start + quote.len();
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

/// `occurrence`-th occurrence of `quote` in plain prose: outside fences, indented code, HTML
/// lines, and unclosed backticks, brackets, parentheses, or angle brackets on its line.
fn find_in_prose_nth(source: &str, quote: &str, occurrence: usize) -> Option<usize> {
    let mut in_fence = false;
    let mut offset = 0;
    let mut seen = 0;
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
            if seen == occurrence {
                return Some(start + pos);
            }
            seen += 1;
        }
    }
    None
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
    let ranges = annotation_mark_ranges(next.0.as_str(), marks);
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

/// Hover card for a mark link: comment text above its author/status line.
pub(crate) fn mark_tooltip(
    url: &SharedString,
    marks: &[AnnotationMark],
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    let Some(mark) = mark_index_from_url(url).and_then(|i| marks.get(i)).cloned() else {
        return Tooltip::new(url.clone()).build(window, cx);
    };
    Tooltip::element(move |_, cx| {
        let muted = cx.theme().muted_foreground;
        v_flex()
            .debug_selector(|| "annotation-mark-tooltip".into())
            .max_w(px(240.0))
            .gap(px(3.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .whitespace_normal()
                    .child(mark.comment.clone()),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(muted)
                    .child(format!("{} · Click to open in Comments", mark.meta)),
            )
    })
    .build(window, cx)
}
