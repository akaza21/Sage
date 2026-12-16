//! Pure text normalization, markdown stripping, loading-state copy, and safe UTF-8
//! case-insensitive substring highlight ranges for Chat Search (`Ctrl+K`).

use std::ops::Range;

use gpui::{
    App, ClickEvent, FontWeight, HighlightStyle, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, StyledText, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};

use crate::theme::SagePalette;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatSearchHitRow {
    pub project_id: String,
    pub project_name: String,
    pub chat_id: String,
    pub title: String,
    pub snippet: Option<String>,
    pub updated_at: i64,
    pub matched_title: bool,
}

/// Returns the empty-state label for Chat Search while keeping async FTS searches calm.
pub const fn chat_search_empty_label(
    has_results: bool,
    search_pending: bool,
) -> Option<&'static str> {
    if has_results {
        None
    } else if search_pending {
        Some("Searching transcripts…")
    } else {
        Some("No matching chats.")
    }
}

/// Strips raw markdown syntax (fenced code headers like ```` ```rust ````, ATX `# ` headings,
/// blockquote `> `, links `[text](url)`, `**bold**`, `~~strike~~`, inline backticks) from a
/// transcript snippet while preserving snake_case identifiers and plain text.
pub fn clean_search_snippet_markdown(raw: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            continue;
        }
        let mut s = trimmed;
        while let Some(rest) = s.strip_prefix('>') {
            s = rest.trim_start();
        }
        let hash_count = s.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hash_count) {
            let after = &s[hash_count..];
            if after.is_empty() || after.starts_with(char::is_whitespace) {
                s = after.trim_start();
            }
        }
        let cleaned = strip_inline_markdown(s);
        if !cleaned.is_empty() {
            parts.push(cleaned);
        }
    }
    parts
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn strip_inline_markdown(input: &str) -> String {
    let unlinked = strip_markdown_links(input);
    let mut out = String::with_capacity(unlinked.len());
    let chars: Vec<char> = unlinked.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '`' {
            i += 1;
            continue;
        }
        if (ch == '*' || ch == '~' || ch == '_') && i + 1 < chars.len() && chars[i + 1] == ch {
            if ch == '_' {
                let prev_alnum = i > 0 && chars[i - 1].is_alphanumeric();
                let next_alnum = i + 2 < chars.len() && chars[i + 2].is_alphanumeric();
                if prev_alnum && next_alnum {
                    out.push(ch);
                    out.push(ch);
                    i += 2;
                    continue;
                }
            }
            i += 2;
            continue;
        }
        if ch == '*' {
            let prev_space_or_start = i == 0 || chars[i - 1].is_whitespace() || chars[i - 1] == '(';
            let next_space_or_end = i + 1 >= chars.len()
                || chars[i + 1].is_whitespace()
                || matches!(chars[i + 1], '.' | ',' | ':' | ';' | ')' | '!' | '?');
            if prev_space_or_start ^ next_space_or_end {
                i += 1;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn strip_markdown_links(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(open_bracket) = rest.find('[') {
        let is_image = open_bracket > 0 && rest.as_bytes()[open_bracket - 1] == b'!';
        let prefix_end = if is_image {
            open_bracket - 1
        } else {
            open_bracket
        };
        let after_open = &rest[open_bracket + 1..];
        if let Some(close_bracket) = after_open.find("](") {
            let label = &after_open[..close_bracket];
            let after_mid = &after_open[close_bracket + 2..];
            if let Some(close_paren) = after_mid.find(')') {
                out.push_str(&rest[..prefix_end]);
                out.push_str(label);
                rest = &after_mid[close_paren + 1..];
                continue;
            }
        }
        out.push_str(&rest[..open_bracket + 1]);
        rest = after_open;
    }
    out.push_str(rest);
    out
}

/// Finds all non-overlapping case-insensitive UTF-8 byte ranges of `query` in `text`.
pub fn find_case_insensitive_match_ranges(text: &str, query: &str) -> Vec<Range<usize>> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() || text.is_empty() {
        return Vec::new();
    }
    let mut lowered = String::with_capacity(text.len());
    let mut lower_to_orig_start: Vec<usize> = Vec::with_capacity(text.len());
    let mut lower_to_orig_end: Vec<usize> = Vec::with_capacity(text.len());
    for (orig_start, ch) in text.char_indices() {
        let orig_end = orig_start + ch.len_utf8();
        for lch in ch.to_lowercase() {
            let start_len = lowered.len();
            lowered.push(lch);
            for _ in start_len..lowered.len() {
                lower_to_orig_start.push(orig_start);
                lower_to_orig_end.push(orig_end);
            }
        }
    }
    let mut ranges = Vec::new();
    let mut search_from = 0;
    while search_from < lowered.len() {
        let Some(rel) = lowered[search_from..].find(&needle) else {
            break;
        };
        let match_start = search_from + rel;
        let match_end = match_start + needle.len();
        if let (Some(&orig_s), Some(&orig_e)) = (
            lower_to_orig_start.get(match_start),
            lower_to_orig_end.get(match_end.saturating_sub(1)),
        ) && orig_s < orig_e
        {
            ranges.push(orig_s..orig_e);
        }
        search_from = match_end;
    }
    ranges
}

fn highlighted_text(text: &str, query: &str, palette: SagePalette) -> StyledText {
    let style = HighlightStyle {
        color: Some(palette.accent_text),
        background_color: Some(palette.accent_surface),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..Default::default()
    };
    let ranges = find_case_insensitive_match_ranges(text, query);
    let highlights: Vec<_> = ranges.into_iter().map(|r| (r, style)).collect();
    StyledText::new(text.to_owned()).with_highlights(highlights)
}

pub(super) fn render_chat_search_row(
    ix: usize,
    row: &ChatSearchHitRow,
    query: &str,
    selected: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let has_snippet = row.snippet.is_some();
    v_flex()
        .id(("chat-search-row", ix))
        .min_h(if has_snippet { px(48.0) } else { px(34.0) })
        .justify_center()
        .gap(px(2.0))
        .px_2p5()
        .py(if has_snippet { px(6.0) } else { px(4.0) })
        .rounded(px(8.0))
        .cursor_pointer()
        .when(selected, |d| d.bg(palette.row_selected))
        .hover(move |s| s.bg(palette.fill_soft))
        .on_click(on_click)
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .flex_1()
                        .min_w_0()
                        .child(
                            Icon::new(IconName::Bot)
                                .xsmall()
                                .text_color(palette.text_muted),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.text_primary)
                                .truncate()
                                .child(highlighted_text(&row.title, query, palette)),
                        ),
                )
                .when(!row.project_name.is_empty(), |d| {
                    d.child(
                        div()
                            .px_1p5()
                            .py(px(1.0))
                            .rounded(px(5.0))
                            .bg(palette.fill_soft)
                            .text_xs()
                            .text_color(palette.text_muted)
                            .flex_shrink_0()
                            .child(row.project_name.clone()),
                    )
                }),
        )
        .when_some(row.snippet.as_ref(), |col, snippet| {
            col.child(
                div()
                    .pl(px(22.0))
                    .text_size(px(11.0))
                    .text_color(palette.text_muted)
                    .truncate()
                    .child(highlighted_text(snippet, query, palette)),
            )
        })
}

pub(super) fn render_chat_search_loading(
    id: &'static str,
    padded: bool,
    palette: SagePalette,
) -> gpui::AnyElement {
    let row = h_flex()
        .gap(px(6.0))
        .items_center()
        .child(crate::loading::render_spinner(
            id,
            crate::loading::SpinnerSize::Xs,
            palette.text_muted,
            true,
        ))
        .child(
            div()
                .text_xs()
                .text_color(palette.text_muted)
                .child("Searching transcripts…"),
        );
    if padded {
        row.px_3().py_3().into_any_element()
    } else {
        row.px_2p5().py_1().into_any_element()
    }
}
