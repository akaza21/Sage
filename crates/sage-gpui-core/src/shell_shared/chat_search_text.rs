//! Pure text normalization, markdown stripping, loading-state copy, and safe UTF-8
//! case-insensitive substring highlight ranges for Chat Search (`Ctrl+K`).

use std::ops::Range;

use gpui::{Div, FontWeight, HighlightStyle, Styled as _, StyledText, px};
use sage_core::text::clip_utf8;
use sage_domain::chat::display_chat_title;

use crate::state::WorkbenchState;
use crate::theme::SagePalette;

pub const MAX_LINE_BYTES: usize = 240;

/// A chat that has no name yet goes by the first line of its unsent text.
pub fn named_by_text(title: &str, unsent: &str) -> String {
    let title = display_chat_title(title);
    match first_line(unsent) {
        line if title == "New chat" && !line.is_empty() => line,
        _ => title,
    }
}

pub fn editor_command_center_label(snap: &WorkbenchState) -> String {
    match &snap.active_project {
        None => "Search files".to_owned(),
        Some(_) if snap.is_active_project_private() => "Local Scratch".to_owned(),
        Some(project) if project.name.trim().is_empty() => "Search files".to_owned(),
        Some(project) => project.name.clone(),
    }
}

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

pub fn first_line(text: &str) -> String {
    let read = lines_without_diagrams(text).find_map(|line| {
        let start = clip_utf8(line, MAX_LINE_BYTES * 4);
        let clean = clean_search_snippet_markdown(start);
        (!clean.is_empty()).then_some((clean, start.len() < line.len()))
    });
    let (clean, is_cut) = read.unwrap_or_default();
    let shown = clip_utf8(&clean, MAX_LINE_BYTES);
    let is_cut = is_cut || shown.len() < clean.len();
    format!("{}{}", shown.trim_end(), if is_cut { "…" } else { "" })
}

pub fn lines_without_diagrams(text: &str) -> impl Iterator<Item = &str> {
    let mut in_diagram = false;
    text.lines().filter(move |line| {
        if line.trim_start().starts_with("```") {
            in_diagram = !in_diagram && line.contains("mermaid");
        }
        !in_diagram
    })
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
        let cleaned = without_line_markdown(s);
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

/// One line as it reads without its heading, emphasis, code and link marks.
pub fn without_line_markdown(line: &str) -> String {
    let hash_count = line.bytes().take_while(|&b| b == b'#').count();
    let after = &line[hash_count..];
    let is_heading = (1..=6).contains(&hash_count)
        && (after.is_empty() || after.starts_with(char::is_whitespace));
    strip_inline_markdown(if is_heading { after.trim_start() } else { line })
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

pub fn highlighted_text(text: &str, matches: &[Range<usize>], palette: &SagePalette) -> StyledText {
    let style = HighlightStyle {
        color: Some(palette.accent_text),
        background_color: Some(palette.accent_surface),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..Default::default()
    };
    let highlights = matches.iter().map(|range| (range.clone(), style));
    StyledText::new(text.to_owned()).with_highlights(highlights)
}

pub fn render_chat_search_loading(palette: &SagePalette) -> Div {
    let id = "chat-search-spinner";
    crate::loading::loading_line(id, "Searching transcripts…", palette)
        .h(px(28.0))
        .px(px(10.0))
}
