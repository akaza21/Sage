//! Fenced code-block parser and rich body renderer for user message bubbles (S-70).
//!
//! Splits user prompts into `Prose` and fenced `CodeBlock` segments so ASCII diagrams and code
//! snippets render in Sage's monospace fallback stack without raw ```` ``` ```` delimiters, while
//! preserving 6-line collapsed soft-fade and Find-in-chat occurrence offsets across segments.

use gpui::{
    AnyElement, HighlightStyle, IntoElement as _, ParentElement as _, SharedString, Styled as _,
    StyledText, div, hsla, prelude::FluentBuilder as _, px,
};
use gpui_component::v_flex;

use super::find_registry::find_case_insensitive_ranges;
use super::items::FindHighlight;
use super::md_style::{CODE_BLOCK_MONO_FONT, code_block_font_fallbacks};
use super::text_drawing::is_text_drawing;
use crate::mermaid::highlight::unwrapped_lines;
use crate::theme::SagePalette;

/// One parsed slice of a user prompt bubble.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserBubbleSegment {
    Prose(String),
    CodeBlock { lang: Option<String>, code: String },
}

fn parse_fence_opener(line: &str) -> Option<(char, usize, Option<String>)> {
    let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    let rest = &line[leading_spaces..];
    let fence_char = rest.chars().next()?;
    if fence_char != '`' && fence_char != '~' {
        return None;
    }
    let fence_len = rest.bytes().take_while(|&b| b == fence_char as u8).count();
    if fence_len < 3 {
        return None;
    }
    let info = &rest[fence_len..];
    // CommonMark: backtick fence info strings cannot contain backticks (keeps inline ```x``` prose).
    if fence_char == '`' && info.contains('`') {
        return None;
    }
    let trimmed = info.trim();
    let lang = (!trimmed.is_empty()).then(|| trimmed.to_owned());
    Some((fence_char, fence_len, lang))
}

fn is_fence_closer(line: &str, fence_char: char, fence_len: usize) -> bool {
    let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
    if leading_spaces > 3 {
        return false;
    }
    let rest = &line[leading_spaces..];
    let count = rest.bytes().take_while(|&b| b == fence_char as u8).count();
    count >= fence_len && rest[count..].trim().is_empty()
}

fn flush_prose(
    buf: &mut Vec<&str>,
    out: &mut Vec<UserBubbleSegment>,
    trim_start: bool,
    trim_end: bool,
) {
    let mut start = 0usize;
    let mut end = buf.len();
    if trim_start {
        while start < end && buf[start].trim().is_empty() {
            start += 1;
        }
    }
    if trim_end {
        while end > start && buf[end - 1].trim().is_empty() {
            end -= 1;
        }
    }
    if start < end {
        out.push(UserBubbleSegment::Prose(buf[start..end].join("\n")));
    }
    buf.clear();
}

/// Parses user message text into `Prose` and fenced `CodeBlock` segments, stripping fence
/// delimiter lines and closing unclosed trailing fences gracefully (e.g. when 6-line clamped).
pub fn parse_user_bubble_segments(text: &str) -> Vec<UserBubbleSegment> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut prose_lines: Vec<&str> = Vec::new();
    let mut active_fence: Option<(char, usize, Option<String>, Vec<&str>)> = None;
    let mut saw_fence = false;

    for line in text.lines() {
        if let Some((f_char, f_len, lang, mut code_lines)) = active_fence.take() {
            if is_fence_closer(line, f_char, f_len) {
                out.push(UserBubbleSegment::CodeBlock {
                    lang,
                    code: code_lines.join("\n"),
                });
            } else {
                code_lines.push(line);
                active_fence = Some((f_char, f_len, lang, code_lines));
            }
        } else if let Some((f_char, f_len, lang)) = parse_fence_opener(line) {
            flush_prose(&mut prose_lines, &mut out, saw_fence, true);
            saw_fence = true;
            active_fence = Some((f_char, f_len, lang, Vec::new()));
        } else {
            prose_lines.push(line);
        }
    }

    if let Some((_, _, lang, code_lines)) = active_fence {
        out.push(UserBubbleSegment::CodeBlock {
            lang,
            code: code_lines.join("\n"),
        });
    } else if !saw_fence {
        return vec![UserBubbleSegment::Prose(text.to_owned())];
    } else {
        flush_prose(&mut prose_lines, &mut out, true, false);
    }

    out
}

/// Counts case-insensitive Find matches on the exact segments rendered by `render_user_bubble_body`
/// (prose + code block language labels and code bodies, excluding stripped fence delimiter lines).
pub fn count_user_bubble_find_matches(text: &str, needle_lower: &str) -> usize {
    if needle_lower.is_empty() || text.is_empty() {
        return 0;
    }
    parse_user_bubble_segments(text)
        .into_iter()
        .map(|seg| match seg {
            UserBubbleSegment::Prose(s) => find_case_insensitive_ranges(&s, needle_lower).len(),
            UserBubbleSegment::CodeBlock { lang, code } => {
                lang.as_deref()
                    .map_or(0, |l| find_case_insensitive_ranges(l, needle_lower).len())
                    + find_case_insensitive_ranges(&code, needle_lower).len()
            }
        })
        .sum()
}

fn count_matches(text: &str, query: Option<&str>) -> usize {
    query
        .filter(|q| !q.is_empty())
        .map_or(0, |q| find_case_insensitive_ranges(text, q).len())
}

pub(super) fn highlighted_text_el(
    text: String,
    hl: FindHighlight<'_>,
    occ_offset: usize,
    is_dark: bool,
) -> AnyElement {
    let Some(needle) = hl.query.filter(|q| !q.is_empty()) else {
        return text.into_any_element();
    };
    let ranges = find_case_insensitive_ranges(&text, needle);
    if ranges.is_empty() {
        return text.into_any_element();
    }
    let inactive_bg = if is_dark {
        hsla(42.0 / 360.0, 0.85, 0.55, 0.28)
    } else {
        hsla(45.0 / 360.0, 0.95, 0.55, 0.36)
    };
    let active_bg = if is_dark {
        hsla(32.0 / 360.0, 0.95, 0.55, 0.62)
    } else {
        hsla(32.0 / 360.0, 0.95, 0.52, 0.58)
    };
    let runs: Vec<_> = ranges
        .into_iter()
        .enumerate()
        .map(|(i, range)| {
            let bg = if hl.active_occurrence == Some(occ_offset + i) {
                active_bg
            } else {
                inactive_bg
            };
            (
                range,
                HighlightStyle {
                    background_color: Some(bg),
                    ..Default::default()
                },
            )
        })
        .collect();
    StyledText::new(text)
        .with_highlights(runs)
        .into_any_element()
}

fn split_last_line(text: &str) -> (String, String) {
    let lines: Vec<&str> = text.lines().collect();
    match lines.split_last() {
        Some((last, rest)) if !rest.is_empty() => (rest.join("\n"), (*last).to_owned()),
        _ => (String::new(), text.to_owned()),
    }
}

fn render_prose_segment(
    text: String,
    fade_last_line: bool,
    hl: FindHighlight<'_>,
    occ_offset: &mut usize,
    palette: &SagePalette,
) -> AnyElement {
    if fade_last_line {
        let (head, tail) = split_last_line(&text);
        let head_off = *occ_offset;
        *occ_offset += count_matches(&head, hl.query);
        let tail_off = *occ_offset;
        *occ_offset += count_matches(&tail, hl.query);
        return v_flex()
            .w_full()
            .min_w_0()
            .when(!head.is_empty(), |col| {
                col.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(px(14.0))
                        .line_height(px(20.0))
                        .text_color(palette.text_primary)
                        .child(highlighted_text_el(head, hl, head_off, palette.is_dark)),
                )
            })
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .whitespace_normal()
                    .text_size(px(14.0))
                    .line_height(px(20.0))
                    .text_color(palette.text_muted)
                    .child(highlighted_text_el(tail, hl, tail_off, palette.is_dark)),
            )
            .into_any_element();
    }

    let off = *occ_offset;
    *occ_offset += count_matches(&text, hl.query);
    div()
        .w_full()
        .min_w_0()
        .whitespace_normal()
        .text_size(px(14.0))
        .line_height(px(20.0))
        .text_color(palette.text_primary)
        .child(highlighted_text_el(text, hl, off, palette.is_dark))
        .into_any_element()
}

fn render_code_segment(
    scroll_id: SharedString,
    lang: Option<String>,
    code: String,
    fade_last_line: bool,
    hl: FindHighlight<'_>,
    occ_offset: &mut usize,
    palette: &SagePalette,
) -> AnyElement {
    let lang_el = lang.map(|label| {
        let off = *occ_offset;
        *occ_offset += count_matches(&label, hl.query);
        div()
            .text_size(px(10.5))
            .line_height(px(14.0))
            .text_color(palette.text_muted)
            .child(highlighted_text_el(label, hl, off, palette.is_dark))
    });

    let keeps_lines = is_text_drawing(&code);
    let code_el: AnyElement = if fade_last_line {
        let (head, tail) = split_last_line(&code);
        let head_off = *occ_offset;
        *occ_offset += count_matches(&head, hl.query);
        let tail_off = *occ_offset;
        *occ_offset += count_matches(&tail, hl.query);
        v_flex()
            .when(!head.is_empty(), |col| {
                col.child(
                    div()
                        .text_color(palette.text_primary)
                        .child(highlighted_text_el(head, hl, head_off, palette.is_dark)),
                )
            })
            .child(
                div()
                    .text_color(palette.text_muted)
                    .child(highlighted_text_el(tail, hl, tail_off, palette.is_dark)),
            )
            .into_any_element()
    } else {
        let off = *occ_offset;
        *occ_offset += count_matches(&code, hl.query);
        div()
            .text_color(palette.text_primary)
            .child(highlighted_text_el(code, hl, off, palette.is_dark))
            .into_any_element()
    };

    let mut code_box = div()
        .when(keeps_lines, |lines| lines.whitespace_nowrap().pb(px(8.0)))
        .font_family(CODE_BLOCK_MONO_FONT)
        .text_size(px(12.5))
        .line_height(px(19.0))
        .child(code_el);
    code_box.style().text.font_fallbacks = Some(code_block_font_fallbacks());
    let code_box = code_box.into_any_element();
    let code_box = if keeps_lines {
        unwrapped_lines(scroll_id, code_box)
    } else {
        code_box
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
        .when_some(lang_el, |box_el, hdr| box_el.child(hdr))
        .child(code_box)
        .into_any_element()
}

/// Renders a user prompt body with fenced code blocks styled in monospace inset containers,
/// keeping Find-in-chat occurrence offsets and collapsed last-line fade intact.
pub(super) fn render_user_bubble_body(
    id_prefix: &str,
    text: &str,
    fade_last_line: bool,
    hl: FindHighlight<'_>,
    palette: &SagePalette,
) -> AnyElement {
    let segments = parse_user_bubble_segments(text);
    if segments.is_empty() {
        return div().w_full().min_w_0().into_any_element();
    }
    let last_idx = segments.len() - 1;
    let mut occ_offset = 0usize;
    let mut col = v_flex().w_full().min_w_0().gap(px(6.0));
    for (idx, seg) in segments.into_iter().enumerate() {
        let fade = fade_last_line && idx == last_idx;
        let child = match seg {
            UserBubbleSegment::Prose(prose) => {
                render_prose_segment(prose, fade, hl, &mut occ_offset, palette)
            }
            UserBubbleSegment::CodeBlock { lang, code } => render_code_segment(
                SharedString::from(format!("ub-code-{id_prefix}-{idx}")),
                lang,
                code,
                fade,
                hl,
                &mut occ_offset,
                palette,
            ),
        };
        col = col.child(child);
    }
    col.into_any_element()
}
