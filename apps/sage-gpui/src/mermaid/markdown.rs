use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, Bounds, Entity, IntoElement, ParentElement, Pixels, ScrollHandle, SharedString,
    Styled, div, prelude::*, px,
};
use gpui_component::{IconName, h_flex, v_flex};

use super::canvas::{DiagramCanvasOptions, render_diagram_canvas_with_options};
use super::svg_safe::svg_tag_starts;
use super::{MAX_DIAGRAMS_PER_MESSAGE, MarkdownSegment};
use crate::agent::chat_pane::selectable_md::{SelectableMarkdown, SelectionScope};
use crate::popover::bounds_tracker;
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
pub(crate) fn is_text_drawing(code: &str) -> bool {
    let drawn = code.lines().filter(|line| is_drawn_line(line)).count();
    drawn > 1 || drawn == 1 && code.lines().count() == 1
}
pub fn may_contain_diagram(markdown: &str) -> bool {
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
        if !text.trim().is_empty() {
            segments.push(MarkdownSegment::Prose(text.to_owned()));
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

    let mut diagrams = 0..;
    let mut diagram = |idx: usize, source: &str, is_svg: bool| {
        let (tag, anchor) = if is_svg { ("s", "svg") } else { ("m", "mmd") };
        let find = find_ctx.as_ref();
        let options = DiagramCanvasOptions {
            scrolls_in: find.map(|find| (scope, find.scroll_handle.clone())),
            ..DiagramCanvasOptions::inline_chat(format!("{id_prefix}-{tag}{idx}"), source, is_svg)
        };
        let card = render_diagram_canvas_with_options(options, state.clone(), p);
        let number = diagrams.next().unwrap_or(0);
        let Some(find) = find else {
            return card;
        };
        let anchor = format!("{}-{anchor}-{number}", find.item_id);
        let jumps_here = find
            .jump_anchor
            .as_ref()
            .filter(|(wanted, _)| *wanted == anchor);
        div()
            .debug_selector(|| format!("diag-anchor-{anchor}"))
            .relative()
            .w_full()
            .children(jumps_here.map(|(_, bounds)| bounds_tracker(bounds.clone())))
            .child(card)
            .into_any_element()
    };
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
            MarkdownSegment::Mermaid(source) => diagram(idx, &source, false),
            MarkdownSegment::Svg(source) => diagram(idx, &source, true),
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
