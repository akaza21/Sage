//! Rendered-text projection for Markdown and UTF-8 safe case-insensitive Find range search.
//!
//! Ensures Find-in-chat occurrence counting (`"k of N"`) matches `TextViewState::rendered_text()`
//! 1-to-1 by stripping Markdown syntax (emphasis delimiters, inline backticks, link/image URLs,
//! headings, list markers, code fences, table pipes) while preserving code contents verbatim.

use std::ops::Range;

use super::md_preprocess::preprocess_chat_markdown;

/// Projects raw chat Markdown into the rendered plain text shown by `TextView`, matching
/// `TextViewState::rendered_text()` for accurate Find-in-chat occurrence counting.
pub fn markdown_to_rendered_plain_text(raw: &str) -> String {
    let preprocessed = preprocess_chat_markdown(raw);
    let mut out = String::with_capacity(preprocessed.len());
    let mut fence: Option<(char, usize)> = None;
    let mut first_line = true;

    for line in preprocessed.lines() {
        let trimmed_start = line.trim_start();
        if let Some((fchar, flen)) = fence {
            if is_closing_fence(trimmed_start, fchar, flen) {
                fence = None;
                continue;
            }
            push_plain_line(&mut out, &mut first_line, line);
            continue;
        }
        if let Some(opened) = parse_opening_fence(trimmed_start) {
            fence = Some(opened);
            continue;
        }

        let trimmed = line.trim();
        if trimmed.is_empty() || is_thematic_break(trimmed) || is_table_delimiter(trimmed) {
            continue;
        }

        let stripped_block = strip_block_prefixes(trimmed);
        if stripped_block.is_empty() {
            continue;
        }

        let rendered = if looks_like_table_row(stripped_block) {
            strip_table_row(stripped_block)
        } else {
            strip_inline_markdown(stripped_block)
        };
        if !rendered.is_empty() {
            push_plain_line(&mut out, &mut first_line, &rendered);
        }
    }
    out
}

fn push_plain_line(out: &mut String, first_line: &mut bool, text: &str) {
    if !*first_line {
        out.push('\n');
    }
    *first_line = false;
    out.push_str(text);
}

fn strip_block_prefixes(mut s: &str) -> &str {
    loop {
        if let Some(rest) = s.strip_prefix('>') {
            s = rest.trim_start();
            continue;
        }
        break;
    }
    let hashes = s.chars().take_while(|&c| c == '#').count();
    if (1..=6).contains(&hashes) && s[hashes..].starts_with([' ', '\t']) {
        let after = s[hashes..].trim();
        return after.trim_end_matches('#').trim_end();
    }
    if let Some(rest) = s
        .strip_prefix("- ")
        .or_else(|| s.strip_prefix("* "))
        .or_else(|| s.strip_prefix("+ "))
    {
        return strip_task_prefix(rest.trim_start());
    }
    let digits = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0
        && digits <= 9
        && s.as_bytes()
            .get(digits)
            .is_some_and(|&b| b == b'.' || b == b')')
        && s.as_bytes()
            .get(digits + 1)
            .is_some_and(|&b| b == b' ' || b == b'\t')
    {
        return strip_task_prefix(s[digits + 2..].trim_start());
    }
    s
}

fn strip_task_prefix(s: &str) -> &str {
    s.strip_prefix("[x] ")
        .or_else(|| s.strip_prefix("[X] "))
        .or_else(|| s.strip_prefix("[ ] "))
        .unwrap_or(s)
}

fn strip_table_row(row: &str) -> String {
    let trimmed = row.trim();
    let inner = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    let cells: Vec<String> = inner
        .split('|')
        .map(|cell| strip_inline_markdown(cell.trim()))
        .filter(|c| !c.is_empty())
        .collect();
    cells.join(" ")
}

fn strip_inline_markdown(input: &str) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        // Backslash escape of ASCII punctuation.
        if b == b'\\' && i + 1 < len && bytes[i + 1].is_ascii_punctuation() {
            out.push(bytes[i + 1] as char);
            i += 2;
            continue;
        }
        // Inline code span: preserve inner text verbatim without stripping delimiters inside.
        if b == b'`' {
            let ticks = bytes[i..].iter().take_while(|&&c| c == b'`').count();
            if let Some(close_rel) = find_closing_backticks(&input[i + ticks..], ticks) {
                let raw_code = &input[i + ticks..i + ticks + close_rel];
                let code = if raw_code.len() >= 2
                    && raw_code.starts_with(' ')
                    && raw_code.ends_with(' ')
                    && !raw_code.bytes().all(|c| c == b' ')
                {
                    &raw_code[1..raw_code.len() - 1]
                } else {
                    raw_code
                };
                out.push_str(code);
                i += ticks + close_rel + ticks;
                continue;
            }
        }
        // Image `![alt](url)` or Link `[label](url)` -> keep visible alt/label, drop URL.
        if (b == b'!' && i + 1 < len && bytes[i + 1] == b'[') || b == b'[' {
            let bracket_start = if b == b'!' { i + 1 } else { i };
            if let Some((label, end_idx)) = parse_inline_link_or_image(input, bracket_start) {
                out.push_str(&strip_inline_markdown(label));
                i = end_idx;
                continue;
            }
        }
        // Autolink `<https://...>` / `<http://...>` / `<mailto:...>`
        if b == b'<'
            && let Some(close_rel) = input[i + 1..].find('>')
        {
            let inner = &input[i + 1..i + 1 + close_rel];
            if (inner.starts_with("http://")
                || inner.starts_with("https://")
                || inner.starts_with("mailto:"))
                && !inner.contains(char::is_whitespace)
            {
                out.push_str(inner);
                i += close_rel + 2;
                continue;
            }
        }
        // Strikethrough `~~`
        if b == b'~' && i + 1 < len && bytes[i + 1] == b'~' {
            i += 2;
            continue;
        }
        // Emphasis `*` / `_`: strip delimiter runs, keeping word-internal `_` like `foo_bar`.
        if b == b'*' || b == b'_' {
            let run = bytes[i..].iter().take_while(|&&c| c == b).count();
            let prev_alnum = i > 0
                && input[..i]
                    .chars()
                    .next_back()
                    .is_some_and(char::is_alphanumeric);
            let next_alnum = input[i + run..]
                .chars()
                .next()
                .is_some_and(char::is_alphanumeric);
            if b == b'_' && prev_alnum && next_alnum {
                out.push_str(&input[i..i + run]);
                i += run;
                continue;
            }
            if run <= 3 {
                i += run;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap_or_default();
        out.push(ch);
        i += ch.len_utf8();
    }
    out.trim_end().to_owned()
}

fn find_closing_backticks(rest: &str, ticks: usize) -> Option<usize> {
    let bytes = rest.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let run = bytes[i..].iter().take_while(|&&c| c == b'`').count();
            if run == ticks {
                return Some(i);
            }
            i += run;
        } else {
            i += 1;
        }
    }
    None
}

fn parse_inline_link_or_image(input: &str, bracket_start: usize) -> Option<(&str, usize)> {
    let bytes = input.as_bytes();
    let mut depth = 0usize;
    let mut i = bracket_start;
    let mut close_bracket = None;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'[' => {
                depth += 1;
                i += 1;
            }
            b']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    close_bracket = Some(i);
                    break;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    let close_b = close_bracket?;
    if bytes.get(close_b + 1) != Some(&b'(') {
        return None;
    }
    let mut paren_depth = 0usize;
    let mut j = close_b + 1;
    while j < bytes.len() {
        match bytes[j] {
            b'\\' => j += 2,
            b'(' => {
                paren_depth += 1;
                j += 1;
            }
            b')' => {
                paren_depth = paren_depth.saturating_sub(1);
                if paren_depth == 0 {
                    return Some((&input[bracket_start + 1..close_b], j + 1));
                }
                j += 1;
            }
            _ => j += 1,
        }
    }
    None
}

fn parse_opening_fence(trimmed_start: &str) -> Option<(char, usize)> {
    let first = trimmed_start.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed_start.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    let rest = &trimmed_start[count..];
    if first == '`' && rest.contains('`') {
        return None;
    }
    Some((first, count))
}

fn is_closing_fence(trimmed_start: &str, fchar: char, min_len: usize) -> bool {
    let count = trimmed_start.chars().take_while(|&c| c == fchar).count();
    count >= min_len && trimmed_start[count..].trim().is_empty()
}

fn is_thematic_break(trimmed: &str) -> bool {
    let non_space: Vec<char> = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    non_space.len() >= 3
        && matches!(non_space[0], '-' | '*' | '_')
        && non_space.iter().all(|&c| c == non_space[0])
}

fn looks_like_table_row(trimmed: &str) -> bool {
    trimmed.contains('|')
}

fn is_table_delimiter(trimmed: &str) -> bool {
    trimmed.contains('-')
        && trimmed.contains('|')
        && trimmed
            .chars()
            .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

/// Finds all non-overlapping case-insensitive occurrences of `needle_lower` inside `haystack`,
/// returning valid UTF-8 byte ranges in `haystack`.
pub fn find_case_insensitive_ranges(haystack: &str, needle_lower: &str) -> Vec<Range<usize>> {
    if haystack.is_empty() || needle_lower.is_empty() {
        return Vec::new();
    }
    let needle_chars: Vec<char> = needle_lower.chars().collect();
    if needle_chars.is_empty() {
        return Vec::new();
    }
    let mut folded: Vec<(char, usize, usize)> = Vec::with_capacity(haystack.len());
    for (byte_idx, ch) in haystack.char_indices() {
        let end_byte = byte_idx + ch.len_utf8();
        for lc in ch.to_lowercase() {
            folded.push((lc, byte_idx, end_byte));
        }
    }
    let n = needle_chars.len();
    if folded.len() < n {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut i = 0usize;
    while i + n <= folded.len() {
        if (0..n).all(|k| folded[i + k].0 == needle_chars[k]) {
            let start = folded[i].1;
            let end = folded[i + n - 1].2;
            out.push(start..end);
            i += n;
        } else {
            i += 1;
        }
    }
    out
}

/// Counts Find-in-chat matches against the rendered plain text of a Markdown message so
/// `"k of N"` agrees 1-to-1 with inline `TextView` highlights.
pub fn count_rendered_markdown_find_matches(raw_markdown: &str, needle_lower: &str) -> usize {
    if raw_markdown.is_empty() || needle_lower.is_empty() {
        return 0;
    }
    let rendered = markdown_to_rendered_plain_text(raw_markdown);
    find_case_insensitive_ranges(&rendered, needle_lower).len()
}
