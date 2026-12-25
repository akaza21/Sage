//! Text drawings (box-drawing diagrams, folder trees, framed tables) that keep their lines and
//! scroll sideways, while every other code box wraps.

use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    SharedString, Styled as _, Window, div, px,
};
use gpui_component::ActiveTheme as _;
use gpui_component::text::TextView;

use super::md_style::{chat_text_view, render_code_block_corner, text_drawing_view};
use super::user_bubble_body::{UserBubbleSegment, parse_user_bubble_segments};
use crate::mermaid::highlight::unwrapped_lines;
use crate::mermaid::{MarkdownSegment, split_mermaid_blocks};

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

/// Draws the code box around `view`, which shows the one fenced block in `fence`.
pub(super) fn render_text_drawing(id: &str, fence: &str, view: AnyElement, cx: &App) -> AnyElement {
    let corner = match parse_user_bubble_segments(fence).into_iter().next() {
        Some(UserBubbleSegment::CodeBlock { lang, code }) => Some(render_code_block_corner(
            lang.map(SharedString::from),
            code.into(),
            cx,
        )),
        _ => None,
    };
    let theme = cx.theme();
    let scroll_id = SharedString::from(format!("{id}-lines"));
    div()
        .id(SharedString::from(format!("{id}-drawing")))
        .relative()
        .w_full()
        .min_w_0()
        .rounded(theme.radius)
        .bg(theme.muted)
        .border_1()
        .border_color(theme.border)
        .child(unwrapped_lines(scroll_id, view))
        .children(corner.map(|corner| div().absolute().top_2().right_2().child(corner)))
        .into_any_element()
}

/// Markdown in a card outside the transcript's own text: plans, thoughts, requests and Peek.
#[derive(IntoElement)]
pub(crate) struct CardMarkdown {
    id: SharedString,
    text: String,
    selectable: bool,
}

impl CardMarkdown {
    pub(crate) fn new(id: impl Into<SharedString>, text: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            selectable: false,
        }
    }

    pub(crate) fn selectable(mut self) -> Self {
        self.selectable = true;
        self
    }
}

impl RenderOnce for CardMarkdown {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            text,
            selectable,
        } = self;
        let view =
            |id: SharedString, text: String| TextView::markdown(id, text).selectable(selectable);
        let segments = if is_text_drawing(&text) {
            split_mermaid_blocks(&text)
        } else {
            Vec::new()
        };
        if !(segments.iter()).any(|part| matches!(part, MarkdownSegment::Drawing(_))) {
            return chat_text_view(view(id, text)).into_any_element();
        }
        let parts = segments.into_iter().enumerate().map(|(index, part)| {
            let part_id = SharedString::from(format!("{id}-p{index}"));
            let text = match part {
                MarkdownSegment::Drawing(fence) => {
                    let lines = text_drawing_view(view(part_id.clone(), fence.clone()));
                    return render_text_drawing(&part_id, &fence, lines.into_any_element(), cx);
                }
                MarkdownSegment::Prose(text) => text,
                MarkdownSegment::Mermaid(source) => format!("```mermaid\n{source}\n```"),
                MarkdownSegment::Svg(source) => format!("```svg\n{source}\n```"),
            };
            chat_text_view(view(part_id, text)).into_any_element()
        });
        gpui_component::v_flex()
            .w_full()
            .gap(px(10.0))
            .children(parts.collect::<Vec<_>>())
            .into_any_element()
    }
}
