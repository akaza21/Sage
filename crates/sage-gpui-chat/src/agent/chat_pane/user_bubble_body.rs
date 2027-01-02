//! The text of a message you sent, with its code blocks.

use gpui::{
    AnyElement, Div, FontFeatures, HighlightStyle, IntoElement as _, ParentElement as _,
    Styled as _, StyledText, prelude::FluentBuilder as _, px,
};
use gpui_component::v_flex;

use super::find_registry::find_case_insensitive_ranges;
use super::md_preprocess::{is_closing_fence, parse_opening_fence};
use super::md_style::{CODE_BLOCK_MONO_FONT, code_block_font_fallbacks, find_background};
use super::md_view::FindHighlight;
use sage_gpui_core::highlight::unwrapped_lines;
use sage_gpui_core::shell_shared::chat_search_text::without_line_markdown;
use sage_gpui_core::state::PLAN_MESSAGE_START;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::words;
use sage_gpui_diagrams::mermaid::is_text_drawing;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserBubbleSegment {
    Prose(String),
    CodeBlock { lang: Option<String>, code: String },
}

fn at_most_three_spaces_in(line: &str) -> Option<&str> {
    let text = line.trim_start_matches(' ');
    (line.len() - text.len() <= 3).then_some(text)
}

/// The text before a code block, without the empty lines that touch a block.
fn end_prose(prose: &mut Vec<&str>, out: &mut Vec<UserBubbleSegment>, is_before_code: bool) {
    let is_empty = |line: &&&str| line.trim().is_empty();
    let after = if out.is_empty() {
        0
    } else {
        prose.iter().take_while(is_empty).count()
    };
    let before = if is_before_code {
        prose.iter().rev().take_while(is_empty).count()
    } else {
        0
    };
    if after + before < prose.len() {
        let lines = &prose[after..prose.len() - before];
        out.push(UserBubbleSegment::Prose(lines.join("\n")));
    }
    prose.clear();
}

/// Splits a message into text and code blocks. A block that is not closed ends with the message.
pub fn parse_user_bubble_segments(text: &str) -> Vec<UserBubbleSegment> {
    let (mut out, mut prose) = (Vec::new(), Vec::new());
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let opened = at_most_three_spaces_in(line)
            .and_then(|line| parse_opening_fence(line).map(|fence| (fence, line)));
        let Some(((mark, length), line)) = opened else {
            prose.push(line);
            continue;
        };
        end_prose(&mut prose, &mut out, true);
        let is_code = |line: &&str| {
            !at_most_three_spaces_in(line).is_some_and(|line| is_closing_fence(line, mark, length))
        };
        let code: Vec<&str> = lines.by_ref().take_while(is_code).collect();
        let lang = line[length..].trim();
        out.push(UserBubbleSegment::CodeBlock {
            lang: (!lang.is_empty()).then(|| lang.to_owned()),
            code: code.join("\n"),
        });
    }
    if !out.is_empty() {
        end_prose(&mut prose, &mut out, false);
    } else if !text.is_empty() {
        out.push(UserBubbleSegment::Prose(text.to_owned()));
    }
    if text.starts_with(PLAN_MESSAGE_START) {
        for segment in &mut out {
            if let UserBubbleSegment::Prose(prose) = segment {
                let lines: Vec<_> = prose.lines().map(without_line_markdown).collect();
                *prose = lines.join("\n");
            }
        }
    }
    out
}

/// Counts the matches of Find in the text the bubble shows.
pub(super) fn count_user_bubble_find_matches(text: &str, needle_lower: &str) -> usize {
    if needle_lower.is_empty() {
        return 0;
    }
    let count = |text: &str| find_case_insensitive_ranges(text, needle_lower).len();
    let segments = parse_user_bubble_segments(text).into_iter();
    let counts = segments.map(|segment| match segment {
        UserBubbleSegment::Prose(text) => count(&text),
        UserBubbleSegment::CodeBlock { lang, code } => {
            lang.as_deref().map_or(0, count) + count(&code)
        }
    });
    counts.sum()
}

struct BubbleText<'a> {
    hl: FindHighlight<'a>,
    palette: &'a SagePalette,
    matches_before: usize,
}

impl BubbleText<'_> {
    fn text(&mut self, text: String) -> AnyElement {
        let Some(needle) = self.hl.query.filter(|query| !query.is_empty()) else {
            return text.into_any_element();
        };
        let ranges = find_case_insensitive_ranges(&text, needle);
        if ranges.is_empty() {
            return text.into_any_element();
        }
        let first = self.matches_before;
        self.matches_before += ranges.len();
        let marks = ranges.into_iter().enumerate().map(|(nth, range)| {
            let is_active = self.hl.active.is_some_and(|(_, at)| at == first + nth);
            let color = find_background(is_active, self.palette.is_dark);
            (
                range,
                HighlightStyle {
                    background_color: Some(color),
                    ..Default::default()
                },
            )
        });
        let marks: Vec<_> = marks.collect();
        StyledText::new(text)
            .with_highlights(marks)
            .into_any_element()
    }

    fn prose(&mut self, text: String) -> AnyElement {
        words(14.0, self.palette.text_primary, self.text(text))
            .w_full()
            .min_w_0()
            .whitespace_normal()
            .line_height(ui_px(20.0))
            .into_any_element()
    }

    fn code(&mut self, scroll_id: String, lang: Option<String>, code: String) -> AnyElement {
        let palette = self.palette;
        let lang = lang
            .map(|lang| words(10.5, palette.text_muted, self.text(lang)).line_height(ui_px(14.0)));
        let keeps_lines = is_text_drawing(&code);
        let mut lines = words(12.5, palette.text_primary, self.text(code))
            .when(keeps_lines, |lines| lines.whitespace_nowrap().pb(px(8.0)))
            .font_family(CODE_BLOCK_MONO_FONT)
            .line_height(ui_px(19.0));
        lines.style().text.font_fallbacks = Some(code_block_font_fallbacks());
        let lines = if keeps_lines {
            unwrapped_lines(scroll_id.into(), lines.into_any_element())
        } else {
            lines.into_any_element()
        };
        v_flex()
            .w_full()
            .min_w_0()
            .px(px(10.0))
            .py(px(8.0))
            .gap(px(4.0))
            .rounded(px(10.0))
            .bg(palette.composer_frame)
            .border_1()
            .border_color(palette.hairline)
            .children(lang)
            .child(lines)
            .into_any_element()
    }
}

pub(super) fn render_user_bubble_body(
    id_prefix: &str,
    text: &str,
    hl: FindHighlight<'_>,
    palette: &SagePalette,
) -> Div {
    let mut body = BubbleText {
        hl,
        palette,
        matches_before: 0,
    };
    let segments = parse_user_bubble_segments(text).into_iter().enumerate();
    let segments = segments.map(|(at, segment)| match segment {
        UserBubbleSegment::Prose(text) => body.prose(text),
        UserBubbleSegment::CodeBlock { lang, code } => {
            body.code(format!("ub-code-{id_prefix}-{at}"), lang, code)
        }
    });
    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(6.0))
        .font_features(FontFeatures::disable_ligatures())
        .children(segments)
}
