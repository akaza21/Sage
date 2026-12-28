use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, Bounds, Div, Entity, Hsla, IntoElement, ParentElement, Pixels, ScrollHandle,
    SharedString, Styled, div, prelude::*, px,
};
use gpui_component::{input::SelectAll, v_flex};

use super::canvas::{DiagramCanvasOptions, render_diagram_canvas_with_options};
use super::svg_safe::svg_tag_starts;
use super::{MAX_DIAGRAMS_PER_MESSAGE, MarkdownSegment};
use crate::agent::annotations::ScopedAnnotationMarks;
use crate::agent::chat_pane::answer_parts::{gap_above_part, split_long_prose};
use crate::agent::chat_pane::find_registry::RenderedFindRegistry;
use crate::agent::chat_pane::selectable_md::{FindHighlight, SelectableMarkdown, SelectionScope};
use crate::popover::bounds_tracker;
use crate::state::WorkbenchState;
use crate::theme::{SagePalette, ui_px};

const ANSWER_TEXT_SIZE: f32 = 14.0;

fn is_drawn_line(line: &str) -> bool {
    let line = line.trim();
    let framed = |edge: char| line.len() > 2 && line.starts_with(edge) && line.ends_with(edge);
    framed('|')
        || (framed('+') && line.contains("--"))
        || line.chars().any(|c| ('\u{2500}'..='\u{259f}').contains(&c))
}
pub(crate) fn is_text_drawing(code: &str) -> bool {
    let drawn = code.lines().filter(|line| is_drawn_line(line)).count();
    drawn > 1 || drawn == 1 && code.lines().count() == 1
}
fn may_contain_diagram(markdown: &str) -> bool {
    markdown.contains("```")
        || markdown
            .as_bytes()
            .windows(4)
            .any(|w| w.eq_ignore_ascii_case(b"<svg"))
}
pub fn needs_segments(segments: &[MarkdownSegment]) -> bool {
    segments
        .iter()
        .any(|s| !matches!(s, MarkdownSegment::Prose(_)))
}
/// The parts an answer is drawn in: its diagrams, its text drawings and the text between them.
pub(crate) fn answer_segments(text: &str) -> Vec<MarkdownSegment> {
    let segments = may_contain_diagram(text).then(|| split_mermaid_blocks(text));
    let segments = segments.filter(|segments| needs_segments(segments));
    let segments = segments.unwrap_or_else(|| vec![MarkdownSegment::Prose(text.to_owned())]);
    let split = |segment| match segment {
        MarkdownSegment::Prose(text) => {
            let parts = split_long_prose(text).into_iter();
            parts.map(MarkdownSegment::Prose).collect()
        }
        other => vec![other],
    };
    segments.into_iter().flat_map(split).collect()
}
struct Fence {
    mark: char,
    len: usize,
    text: String,
    body_at: usize,
    diagram: Option<fn(String) -> MarkdownSegment>,
}

impl Fence {
    fn open(line: &str) -> Option<Self> {
        let trimmed = line.trim();
        let mark = trimmed.chars().next().filter(|c| matches!(c, '`' | '~'))?;
        let info = trimmed.trim_start_matches(mark);
        let len = trimmed.len() - info.len();
        if len < 3 || (mark == '`' && info.contains('`')) {
            return None;
        }
        let language = info.split_whitespace().next().unwrap_or("");
        let is = |name| mark == '`' && language.eq_ignore_ascii_case(name);
        Some(Self {
            mark,
            len,
            text: line.to_owned(),
            body_at: line.len(),
            diagram: if is("mermaid") {
                Some(MarkdownSegment::Mermaid)
            } else if is("svg") {
                Some(MarkdownSegment::Svg)
            } else {
                None
            },
        })
    }

    fn closes_with(&self, line: &str) -> bool {
        let line = line.trim();
        line.len() >= self.len && line.chars().all(|c| c == self.mark)
    }
}

pub fn split_mermaid_blocks(markdown: &str) -> Vec<MarkdownSegment> {
    let (mut segments, mut prose, mut diagrams) = (Vec::new(), String::new(), 0);
    let mut open: Option<Fence> = None;
    for line in markdown.split_inclusive('\n') {
        if let Some(mut fence) = open.take() {
            let body_end = fence.text.len();
            fence.text.push_str(line);
            if !fence.closes_with(line) {
                open = Some(fence);
            } else if let Some(diagram) = fence.diagram {
                push_prose_with_raw_svgs(&mut prose, &mut segments, &mut diagrams);
                segments.push(diagram(fence.text[fence.body_at..body_end].to_owned()));
                diagrams += 1;
            } else if fence.text.starts_with(fence.mark) && is_text_drawing(&fence.text) {
                segments.push(MarkdownSegment::Drawing(fence.text));
            } else {
                push_or_merge_prose(&mut segments, fence.text);
            }
            continue;
        }
        let Some(mut fence) = Fence::open(line) else {
            prose.push_str(line);
            continue;
        };
        if diagrams >= MAX_DIAGRAMS_PER_MESSAGE {
            fence.diagram = None;
        }
        if fence.diagram.is_none() {
            push_prose_with_raw_svgs(&mut prose, &mut segments, &mut diagrams);
        }
        open = Some(fence);
    }
    let is_blank = !prose.is_empty() && prose.trim().is_empty();
    push_prose_with_raw_svgs(&mut prose, &mut segments, &mut diagrams);
    if is_blank && segments.is_empty() {
        segments.push(MarkdownSegment::Prose(prose));
    }
    if let Some(fence) = open {
        push_or_merge_prose(&mut segments, fence.text);
    }
    segments
}

fn push_or_merge_prose(segments: &mut Vec<MarkdownSegment>, text: String) {
    if let Some(MarkdownSegment::Prose(before)) = segments.last_mut() {
        before.push_str(&text);
    } else {
        segments.push(MarkdownSegment::Prose(text));
    }
}

fn push_prose_with_raw_svgs(
    prose: &mut String,
    segments: &mut Vec<MarkdownSegment>,
    diagrams: &mut usize,
) {
    let text = std::mem::take(prose);
    let push_prose = |segments: &mut Vec<MarkdownSegment>, text: &str| {
        if !text.trim().is_empty() || matches!(segments.last(), Some(MarkdownSegment::Prose(_))) {
            push_or_merge_prose(segments, text.to_owned());
        }
    };
    let lower = text.to_ascii_lowercase();
    let mut at = 0;
    for start in svg_tag_starts(&lower) {
        let is_quoted = lower[..start].ends_with('`');
        let is_whole = lower[start..].len() > "<svg".len();
        if start < at || is_quoted || !is_whole {
            continue;
        }
        let close = lower[start..].find("</svg>");
        let Some(close) = close.filter(|_| *diagrams < MAX_DIAGRAMS_PER_MESSAGE) else {
            break;
        };
        push_prose(segments, &text[at..start]);
        at = start + close + "</svg>".len();
        segments.push(MarkdownSegment::Svg(text[start..at].to_owned()));
        *diagrams += 1;
    }
    push_prose(segments, &text[at..]);
}

pub type JumpAnchorSlot = Rc<Cell<Option<Bounds<Pixels>>>>;
pub(crate) struct ChatMarkdown<'a> {
    pub(crate) id: String,
    pub(crate) item_id: &'a str,
    pub(crate) find: FindHighlight<'a>,
    pub(crate) scope: SelectionScope,
    pub(crate) scroll_handle: ScrollHandle,
    pub(crate) jump_anchor: Option<(&'a str, JumpAnchorSlot)>,
    pub(crate) annotation_marks: Option<&'a ScopedAnnotationMarks>,
    pub(crate) color: Hsla,
}

impl ChatMarkdown<'_> {
    pub(crate) fn render(
        self,
        text: &str,
        state: &Entity<WorkbenchState>,
        palette: &SagePalette,
    ) -> AnyElement {
        let (mut diagrams, mut after_prose) = (0, None);
        let parts = answer_segments(text).into_iter().enumerate();
        let parts = parts.map(|(ix, segment)| {
            let is_prose = matches!(segment, MarkdownSegment::Prose(_));
            let gap = match (&segment, after_prose.replace(is_prose)) {
                (_, None) => px(0.0).into(),
                (MarkdownSegment::Prose(text), Some(true)) => {
                    gap_above_part(text, ui_px(ANSWER_TEXT_SIZE))
                }
                _ => px(10.0).into(),
            };
            let (tag, name, source) = match segment {
                MarkdownSegment::Mermaid(source) => ("m", "mmd", source),
                MarkdownSegment::Svg(source) => ("s", "svg", source),
                MarkdownSegment::Prose(_) | MarkdownSegment::Drawing(_) => {
                    return self.words(ix, segment, state).mt(gap);
                }
            };
            let id = format!("{}-{tag}{ix}", self.id);
            let options = DiagramCanvasOptions {
                scrolls_in: Some((self.scope, self.scroll_handle.clone())),
                ..DiagramCanvasOptions::inline_chat(id, &source, name == "svg")
            };
            let card = render_diagram_canvas_with_options(options, state.clone(), palette);
            let anchor = format!("{}-{name}-{diagrams}", self.item_id);
            diagrams += 1;
            let jump = self.jump_anchor.as_ref();
            let jump = jump.filter(|(wanted, _)| *wanted == anchor);
            div()
                .debug_selector(|| format!("diag-anchor-{anchor}"))
                .relative()
                .w_full()
                .mt(gap)
                .children(jump.map(|(_, bounds)| bounds_tracker(bounds.clone())))
                .child(card)
        });
        let (scope, item_id) = (self.scope, self.item_id.to_owned());
        let body = v_flex()
            .w_full()
            .line_height(ui_px(22.75))
            .text_color(self.color)
            .children(parts)
            .debug_selector(|| self.id.clone())
            .capture_action(move |_: &SelectAll, _, cx| {
                cx.stop_propagation();
                for (_, view) in RenderedFindRegistry::views_for_item(scope, &item_id, cx) {
                    view.update(cx, |view, cx| view.select_all(cx));
                }
            });
        self.find.frame(body, palette).into_any_element()
    }

    fn words(&self, ix: usize, segment: MarkdownSegment, state: &Entity<WorkbenchState>) -> Div {
        let keeps_lines = matches!(segment, MarkdownSegment::Drawing(_));
        let (MarkdownSegment::Prose(text)
        | MarkdownSegment::Drawing(text)
        | MarkdownSegment::Mermaid(text)
        | MarkdownSegment::Svg(text)) = segment;
        let scroll_handle = self.scroll_handle.clone();
        let id = match ix {
            0 => self.id.clone(),
            _ => format!("{}-p{ix}", self.id),
        };
        let mut words = SelectableMarkdown::new(SharedString::from(id), text, self.scope)
            .state(state.clone())
            .keep_lines(keeps_lines)
            .rest_far_away()
            .find_in(self.item_id, ix, self.find, scroll_handle);
        let marks = self.annotation_marks;
        if let Some(marks) = marks.and_then(|marks| marks.for_block(self.item_id, ix)) {
            words = words.annotation_marks(marks.clone());
        }
        div()
            .w_full()
            .text_size(ui_px(ANSWER_TEXT_SIZE))
            .child(words)
    }
}
