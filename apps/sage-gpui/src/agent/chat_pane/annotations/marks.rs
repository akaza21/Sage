use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use gpui::{
    AnyView, App, Entity, FontWeight, Hsla, InteractiveElement as _, ParentElement as _,
    SharedString, Styled as _, Window, div, hsla, px,
};
use gpui_component::text::{RangeHighlight, RenderedText, TextViewState};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, v_flex};
use sage_core::text::clip_utf8;

use crate::state::{CitationSource, ComposerCitationMeta, WorkbenchState};

const MARK_LINK: &str = "](sage-annotation:";
const MARK_SCHEME: &str = "sage-annotation:";
const MAX_LINKED_QUOTE_BYTES: usize = 400;
pub const PENDING_MARK: &str = "__pending__";

pub fn transcript_block_key(item_id: &str, seg_idx: usize) -> String {
    if seg_idx == 0 {
        item_id.to_owned()
    } else {
        format!("{item_id}#s{seg_idx}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnotationMark {
    pub id: String,
    pub quote: String,
    pub comment: String,
    pub footer: String,
    pub occurrence: usize,
}

impl AnnotationMark {
    pub fn pending(quote: String, occurrence: usize) -> Self {
        Self {
            id: PENDING_MARK.to_owned(),
            quote,
            comment: "Adding comment…".to_owned(),
            footer: "Selected text".to_owned(),
            occurrence,
        }
    }
}

pub type AnnotationMarkClick = Arc<dyn Fn(&str, &mut Window, &mut App) + Send + Sync>;

#[derive(Clone)]
pub struct AnnotationMarks {
    pub marks: Arc<Vec<AnnotationMark>>,
    pub on_click: AnnotationMarkClick,
}

#[derive(Clone, Default)]
pub struct ScopedAnnotationMarks {
    by_block: HashMap<String, AnnotationMarks>,
}

impl ScopedAnnotationMarks {
    pub fn for_block(&self, item_id: &str, seg_idx: usize) -> Option<&AnnotationMarks> {
        self.by_block.get(&transcript_block_key(item_id, seg_idx))
    }

    pub fn for_transcript(
        state: &WorkbenchState,
        chat_key: &str,
        pending: Option<&ComposerCitationMeta>,
        on_click: AnnotationMarkClick,
    ) -> Option<Self> {
        let mut grouped: HashMap<&String, Vec<AnnotationMark>> = HashMap::new();
        for chip in state.context_chips_for(chat_key) {
            if let Some(cited) = &chip.citation
                && cited.source == CitationSource::Transcript
                && let Some(block) = &cited.message_id
            {
                let comment = cited.comment.as_deref().map(str::trim);
                let comment = comment.filter(|c| !c.is_empty());
                grouped.entry(block).or_default().push(AnnotationMark {
                    id: chip.id.clone(),
                    quote: cited.quote.clone(),
                    comment: comment.unwrap_or("Quoted in composer").to_owned(),
                    footer: "Citation · Click to edit".to_owned(),
                    occurrence: cited.occurrence,
                });
            }
        }
        if let Some(pending) = pending
            && let Some(block) = &pending.message_id
        {
            let mark = AnnotationMark::pending(pending.quote.clone(), pending.occurrence);
            grouped.entry(block).or_default().push(mark);
        }
        let marked = |(block, marks): (&String, _)| {
            let (marks, on_click) = (Arc::new(marks), Arc::clone(&on_click));
            (block.clone(), AnnotationMarks { marks, on_click })
        };
        (!grouped.is_empty()).then(|| Self {
            by_block: grouped.into_iter().map(marked).collect(),
        })
    }
}

pub fn format_selection_anchor(version: u32, occurrence: usize) -> String {
    let version = version.max(1);
    match occurrence {
        0 => format!("Selection · v{version}"),
        n => format!("Selection · v{version} · #{}", n + 1),
    }
}

pub fn occurrence_from_anchor(anchor: &str) -> usize {
    anchor
        .rsplit_once("· #")
        .and_then(|(_, number)| number.trim().parse::<usize>().ok()?.checked_sub(1))
        .unwrap_or(0)
}

pub fn occurrence_index_for_range(source: &str, quote: &str, range_start: usize) -> usize {
    let (plain, start) = unwrap_mark_links(source, clip_utf8(source, range_start).len());
    quote_positions(&plain, quote)
        .into_iter()
        .filter(|&at| at < start)
        .count()
}

pub fn count_quote(source: &str, quote: &str) -> usize {
    quote_positions(source, quote).len()
}

fn unwrap_mark_links(source: &str, offset: usize) -> (String, usize) {
    let mut plain = String::with_capacity(source.len());
    let (mut cursor, mut removed) = (0, 0);
    for (middle, _) in source.match_indices(MARK_LINK) {
        let Some(before) = source.get(cursor..middle) else {
            continue;
        };
        let after = &source[middle + 2..];
        let open = before.rfind(['[', ']', '\n']);
        let open = open.filter(|&at| before[at..].starts_with('['));
        let close = after.find([')', '\n']);
        let close = close.filter(|&at| after[at..].starts_with(')'));
        let (Some(open), Some(close)) = (open, close) else {
            continue;
        };
        plain.push_str(&before[..open]);
        plain.push_str(&before[open + 1..]);
        removed += usize::from(offset > cursor + open);
        cursor = middle + 2 + close + 1;
        removed += offset.clamp(middle, cursor) - middle;
    }
    plain.push_str(&source[cursor..]);
    (plain, offset - removed)
}

pub fn slice_marks_for_segment(
    marks: &AnnotationMarks,
    segment: &str,
    seen_before: &mut [usize],
) -> AnnotationMarks {
    let mut local = Vec::new();
    for (mark, seen) in marks.marks.iter().zip(seen_before) {
        let here = *seen..*seen + count_quote(segment, &mark.quote);
        if here.contains(&mark.occurrence) {
            let mut mark = mark.clone();
            mark.occurrence -= here.start;
            local.push(mark);
        }
        *seen = here.end;
    }
    AnnotationMarks {
        marks: Arc::new(local),
        on_click: Arc::clone(&marks.on_click),
    }
}

fn is_free(range: &Range<usize>, mut taken: impl Iterator<Item = Range<usize>>) -> bool {
    taken.all(|other| range.end <= other.start || range.start >= other.end)
}

pub type LinkedSpans = Vec<Option<Range<usize>>>;

pub fn link_annotation_marks(source: &str, marks: &[AnnotationMark]) -> (String, LinkedSpans) {
    let mut links: Vec<(Range<usize>, usize)> = Vec::new();
    for (idx, mark) in marks.iter().enumerate() {
        let quote = mark.quote.trim();
        if !is_linkable(quote) {
            continue;
        }
        let at = quote_positions(source, quote).into_iter();
        if let Some(range) = at.map(|at| at..at + quote.len()).nth(mark.occurrence)
            && is_free(&range, links.iter().map(|(taken, _)| taken.clone()))
        {
            links.push((range, idx));
        }
    }
    links.sort_by_key(|(range, _)| range.start);
    let mut spans = vec![None; marks.len()];
    let (mut linked, mut cursor) = (String::with_capacity(source.len()), 0);
    for (range, idx) in links {
        linked.push_str(&source[cursor..range.start]);
        let start = linked.len();
        linked.push_str(&format!("[{}{MARK_LINK}{idx})", &source[range.clone()]));
        spans[idx] = Some(start..linked.len());
        cursor = range.end;
    }
    linked.push_str(&source[cursor..]);
    (linked, spans)
}

pub fn mark_ranges(
    text: &str,
    rendered: Option<&RenderedText>,
    marks: &[AnnotationMark],
    spans: &[Option<Range<usize>>],
) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for (idx, mark) in marks.iter().enumerate() {
        let span = spans.get(idx).cloned().flatten();
        let range = span
            .and_then(|span| rendered?.range_for_source(span))
            .or_else(|| {
                let quote = Some(mark.quote.trim()).filter(|quote| !quote.is_empty())?;
                let (start, _) = text.match_indices(quote).nth(mark.occurrence)?;
                Some(start..start + quote.len())
            });
        if let Some(range) = range
            && is_free(&range, ranges.iter().cloned())
        {
            ranges.push(range);
        }
    }
    ranges.sort_by_key(|range| range.start);
    ranges
}

pub fn mark_index_from_url(url: &str) -> Option<usize> {
    url.strip_prefix(MARK_SCHEME)?.parse().ok()
}

fn is_linkable(quote: &str) -> bool {
    !quote.is_empty()
        && quote.len() <= MAX_LINKED_QUOTE_BYTES
        && !quote.contains(|c| "\n\r[]()`<>\\|".contains(c))
}

fn quote_positions(source: &str, quote: &str) -> Vec<usize> {
    let quote = quote.trim();
    if quote.is_empty() {
        return Vec::new();
    }
    if !is_linkable(quote) {
        return source.match_indices(quote).map(|(at, _)| at).collect();
    }
    let (mut in_fence, mut offset, mut positions) = (false, 0, Vec::new());
    for line in source.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
        } else if !in_fence
            && !trimmed.starts_with('<')
            && !line.starts_with(['\t'])
            && !line.starts_with("    ")
        {
            let is_prose = |before: &str| {
                let count = |c| before.matches(c).count();
                count('`') % 2 == 0
                    && [('[', ']'), ('(', ')'), ('<', '>')]
                        .into_iter()
                        .all(|(open, close)| count(open) == count(close))
            };
            let found = line.match_indices(quote);
            let found = found.filter(|(at, _)| is_prose(&line[..*at]));
            positions.extend(found.map(|(at, _)| start + at));
        }
    }
    positions
}

fn mark_background(is_dark: bool) -> Hsla {
    if is_dark {
        hsla(214.0 / 360.0, 0.78, 0.60, 0.24)
    } else {
        hsla(221.0 / 360.0, 0.83, 0.53, 0.18)
    }
}

pub(crate) struct PaintedMarks {
    text: RenderedText,
    marks: Arc<Vec<AnnotationMark>>,
    is_dark: bool,
}

pub(crate) fn paint_marks(
    view_id: &gpui::ElementId,
    view: &Entity<TextViewState>,
    marks: Option<&AnnotationMarks>,
    spans: &[Option<Range<usize>>],
    window: &mut Window,
    cx: &mut App,
) -> Entity<Option<PaintedMarks>> {
    let key = SharedString::from(format!("smd-marks/{view_id}"));
    let painted = window.use_keyed_state(key, cx, |_, _| None::<PaintedMarks>);
    let next = marks.filter(|m| !m.marks.is_empty()).map(|m| PaintedMarks {
        text: view.read(cx).rendered_text(),
        marks: Arc::clone(&m.marks),
        is_dark: cx.theme().is_dark(),
    });
    let is_same = match (painted.read(cx), &next) {
        (None, None) => true,
        (Some(old), Some(new)) => {
            old.is_dark == new.is_dark && old.marks == new.marks && old.text == new.text
        }
        _ => false,
    };
    if is_same {
        return painted;
    }
    let highlights = next.as_ref().map_or_else(Vec::new, |next| {
        let color = mark_background(next.is_dark);
        mark_ranges(next.text.as_str(), Some(&next.text), &next.marks, spans)
            .into_iter()
            .map(|range| RangeHighlight::new(range, color))
            .collect()
    });
    view.update(cx, |view, cx| {
        if highlights.is_empty() || view.set_range_highlights(highlights, cx).is_err() {
            view.clear_range_highlights(cx);
        }
    });
    painted.update(cx, |painted, _| *painted = next);
    painted
}

pub(crate) fn mark_tooltip(
    url: &SharedString,
    painted: &Entity<Option<PaintedMarks>>,
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    let Some(idx) = mark_index_from_url(url) else {
        return Tooltip::new(url.clone()).build(window, cx);
    };
    let painted = painted.clone();
    Tooltip::element(move |_, cx| {
        let painted = painted.read(cx).as_ref();
        let mark = painted.and_then(|painted| painted.marks.get(idx));
        let (comment, footer) = mark.map_or_else(Default::default, |mark| {
            (mark.comment.clone(), mark.footer.clone())
        });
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
            .child(crate::ui::words(10.5, cx.theme().muted_foreground, footer))
    })
    .build(window, cx)
}
