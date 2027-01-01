use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, Bounds, Div, Entity, Hsla, IntoElement, ParentElement, Pixels, ScrollHandle,
    SharedString, Styled, div, prelude::*, px,
};
use gpui_component::{input::SelectAll, v_flex};

use crate::agent::annotations::ScopedAnnotationMarks;
use crate::agent::chat_pane::answer_parts::{gap_above_part, split_long_prose};
use crate::agent::chat_pane::find_registry::RenderedFindRegistry;
use crate::agent::chat_pane::selectable_md::{FindHighlight, SelectableMarkdown, SelectionScope};
use sage_gpui_core::mermaid_fence::{MarkdownSegment, needs_segments, split_mermaid_blocks};
use sage_gpui_core::popover::bounds_tracker;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_diagrams::mermaid::canvas::{
    DiagramCanvasOptions, render_diagram_canvas_with_options,
};

const ANSWER_TEXT_SIZE: f32 = 14.0;

fn may_contain_diagram(markdown: &str) -> bool {
    markdown.contains("```")
        || markdown
            .as_bytes()
            .windows(4)
            .any(|w| w.eq_ignore_ascii_case(b"<svg"))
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
            let options = DiagramCanvasOptions::inline_chat(id, &source, name == "svg")
                .with_scrolls_in(self.scope, self.scroll_handle.clone());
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
