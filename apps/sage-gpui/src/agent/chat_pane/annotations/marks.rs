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

use super::quote_places::{QuotePlace, is_free, places_in_parts, quote_places};
use crate::state::{CitationSource, ComposerCitationMeta, WorkbenchState};

const MARK_LINK: &str = "](sage-annotation:";
const MARK_SCHEME: &str = "sage-annotation:";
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

/// Which place of `quote` in `source` the selection that starts at `range_start` covers.
pub fn occurrence_index_for_range(source: &str, quote: &str, range_start: usize) -> usize {
    let (plain, start) = unwrap_mark_links(source, clip_utf8(source, range_start).len());
    let places = quote_places(&plain, quote).into_iter().enumerate();
    places
        .min_by_key(|(_, place)| place.range.start.abs_diff(start))
        .map_or(0, |(nth, _)| nth)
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

/// The marks of a text that is shown in `parts`, for each part.
pub fn marks_in_parts<T: AsRef<str>>(marks: &AnnotationMarks, parts: &[T]) -> Vec<AnnotationMarks> {
    let mut marks_of = vec![Vec::new(); parts.len()];
    for mark in marks.marks.iter() {
        let places = places_in_parts(parts, &mark.quote);
        if let Some(&(part, occurrence)) = places.get(mark.occurrence) {
            let mark = mark.clone();
            marks_of[part].push(AnnotationMark { occurrence, ..mark });
        }
    }
    let in_part = |local| AnnotationMarks {
        marks: Arc::new(local),
        on_click: Arc::clone(&marks.on_click),
    };
    marks_of.into_iter().map(in_part).collect()
}

pub type LinkedSpans = Vec<Option<Range<usize>>>;

pub fn link_annotation_marks(source: &str, marks: &[AnnotationMark]) -> (String, LinkedSpans) {
    let mut places: Vec<(QuotePlace, usize)> = Vec::new();
    for (idx, mark) in marks.iter().enumerate() {
        if let Some(place) = quote_places(source, &mark.quote)
            .into_iter()
            .nth(mark.occurrence)
            && is_free(
                &place.range,
                places.iter().map(|(taken, _)| taken.range.clone()),
            )
        {
            places.push((place, idx));
        }
    }
    places.sort_by_key(|(place, _)| place.range.start);
    let mut spans = vec![None; marks.len()];
    let (mut linked, mut cursor) = (String::with_capacity(source.len()), 0);
    for (place, idx) in places {
        linked.push_str(&source[cursor..place.range.start]);
        let start = linked.len();
        cursor = place.range.start;
        for part in place.linkable {
            linked.push_str(&source[cursor..part.start]);
            linked.push_str(&format!("[{}{MARK_LINK}{idx})", &source[part.clone()]));
            cursor = part.end;
        }
        linked.push_str(&source[cursor..place.range.end]);
        cursor = place.range.end;
        spans[idx] = Some(start..linked.len());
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
