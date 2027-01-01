//! Pure deterministic top-level Markdown block splitter (`MAX_MARKDOWN_GUTTER_BLOCKS`) and
//! cross-block annotation mark distributor for Markdown artifact previews.

use std::sync::Arc;

use crate::agent::chat_pane::selectable_md::{
    AnnotationMark, AnnotationMarks, marks_in_parts, places_in_parts,
};

pub const MAX_MARKDOWN_GUTTER_BLOCKS: usize = 256;
const MAX_EXCERPT_CHARS: usize = 120;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownBlock {
    pub start_line: usize,
    pub end_line: usize,
    pub excerpt: String,
    pub raw: String,
}

pub(super) fn clean_excerpt(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = if let Some(rest) = strip_atx_heading(trimmed) {
        rest
    } else if let Some(rest) = trimmed.strip_prefix('>') {
        rest.trim_start_matches(['>', ' ', '\t'])
    } else if let Some(rest) = strip_list_marker(trimmed) {
        rest
    } else if trimmed.starts_with('|') || trimmed.ends_with('|') {
        trimmed.trim_matches('|')
    } else {
        trimmed
    };
    let mut out = String::new();
    for word in stripped.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
        if out.chars().count() >= MAX_EXCERPT_CHARS {
            break;
        }
    }
    out.chars().take(MAX_EXCERPT_CHARS).collect()
}

fn strip_atx_heading(trimmed: &str) -> Option<&str> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &trimmed[hashes..];
    if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
        return None;
    }
    Some(rest.trim().trim_end_matches('#').trim())
}

fn fence_opener(trimmed: &str) -> Option<(char, usize)> {
    let ch = trimmed.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == ch).count();
    if count < 3 || (ch == '`' && trimmed[count..].contains('`')) {
        return None;
    }
    Some((ch, count))
}

fn is_fence_closer(trimmed: &str, ch: char, min_len: usize) -> bool {
    let count = trimmed.chars().take_while(|&c| c == ch).count();
    count >= min_len && trimmed[count..].trim().is_empty()
}

fn is_thematic_break(trimmed: &str) -> bool {
    let (mut marker, mut count) = (None, 0usize);
    for ch in trimmed.chars() {
        match ch {
            ' ' | '\t' => continue,
            '-' | '*' | '_' => {
                if marker.is_some_and(|m| m != ch) {
                    return false;
                }
                marker = Some(ch);
                count += 1;
            }
            _ => return false,
        }
    }
    count >= 3
}

fn is_setext_underline(trimmed: &str) -> bool {
    trimmed.len() >= 2 && (trimmed.bytes().all(|b| b == b'=') || trimmed.bytes().all(|b| b == b'-'))
}

fn is_table_divider(trimmed: &str) -> bool {
    !trimmed.is_empty()
        && trimmed.contains('-')
        && trimmed
            .bytes()
            .all(|b| matches!(b, b'|' | b'-' | b':' | b' ' | b'\t'))
}

fn strip_list_marker(trimmed: &str) -> Option<&str> {
    for prefix in ["- ", "* ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return Some(rest.trim());
        }
    }
    if matches!(trimmed, "-" | "*" | "+") {
        return Some("");
    }
    let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        let after = &trimmed[digits..];
        if let Some(rest) = after
            .strip_prefix(". ")
            .or_else(|| after.strip_prefix(") "))
        {
            return Some(rest.trim());
        }
    }
    None
}

fn is_list_item(trimmed: &str) -> bool {
    strip_list_marker(trimmed).is_some()
}

fn is_table_start(lines: &[&str], idx: usize) -> bool {
    lines[idx].contains('|')
        && lines
            .get(idx + 1)
            .is_some_and(|next| is_table_divider(next.trim()))
}

fn starts_block_boundary(lines: &[&str], idx: usize, trimmed: &str) -> bool {
    strip_atx_heading(trimmed).is_some()
        || fence_opener(trimmed).is_some()
        || trimmed.starts_with('>')
        || is_list_item(trimmed)
        || is_thematic_break(trimmed)
        || is_table_start(lines, idx)
}

/// Splits top-level logical Markdown blocks with exact 1-based line ranges, capped at
/// [`MAX_MARKDOWN_GUTTER_BLOCKS`] (coalescing any remaining tail into the final block).
pub fn split_markdown_blocks(markdown: &str) -> Vec<MarkdownBlock> {
    let lines: Vec<&str> = markdown
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let total = lines.len();
    let mut blocks = Vec::new();
    let mut i = 0usize;

    while i < total {
        while i < total && lines[i].trim().is_empty() {
            i += 1;
        }
        if i >= total {
            break;
        }
        if blocks.len() + 1 == MAX_MARKDOWN_GUTTER_BLOCKS {
            let last = (i..total)
                .rev()
                .find(|&idx| !lines[idx].trim().is_empty())
                .unwrap_or(i);
            blocks.push(MarkdownBlock {
                start_line: i + 1,
                end_line: last + 1,
                excerpt: clean_excerpt(lines[i]),
                raw: lines[i..=last].join("\n"),
            });
            break;
        }

        let start = i;
        let trimmed = lines[i].trim();
        let (end, excerpt) = if let Some((ch, min_len)) = fence_opener(trimmed) {
            let mut j = i + 1;
            while j < total && !is_fence_closer(lines[j].trim(), ch, min_len) {
                j += 1;
            }
            let end = j.min(total - 1);
            let inner = lines[start + 1..end]
                .iter()
                .copied()
                .find(|line| !line.trim().is_empty());
            (end, clean_excerpt(inner.unwrap_or(lines[start])))
        } else if strip_atx_heading(trimmed).is_some() || is_thematic_break(trimmed) {
            (start, clean_excerpt(lines[start]))
        } else if is_table_start(&lines, start) {
            let mut j = start + 2;
            while j < total {
                let t = lines[j].trim();
                if t.is_empty()
                    || !t.contains('|')
                    || strip_atx_heading(t).is_some()
                    || fence_opener(t).is_some()
                {
                    break;
                }
                j += 1;
            }
            (j - 1, clean_excerpt(lines[start]))
        } else if trimmed.starts_with('>') {
            let mut j = start + 1;
            while j < total {
                let t = lines[j].trim();
                if t.is_empty() || (!t.starts_with('>') && starts_block_boundary(&lines, j, t)) {
                    break;
                }
                j += 1;
            }
            (j - 1, clean_excerpt(lines[start]))
        } else if is_list_item(trimmed) {
            let (mut j, mut last_non_blank) = (start + 1, start);
            while j < total {
                let t = lines[j].trim();
                if t.is_empty() {
                    let next = (j + 1..total).find(|&k| !lines[k].trim().is_empty());
                    let continues = next.is_some_and(|k| {
                        lines[k].starts_with("  ")
                            || lines[k].starts_with('\t')
                            || is_list_item(lines[k].trim())
                    });
                    if continues {
                        j += 1;
                        continue;
                    }
                    break;
                }
                if !lines[j].starts_with("  ")
                    && !lines[j].starts_with('\t')
                    && !is_list_item(t)
                    && starts_block_boundary(&lines, j, t)
                {
                    break;
                }
                last_non_blank = j;
                j += 1;
            }
            (last_non_blank, clean_excerpt(lines[start]))
        } else {
            let mut j = start + 1;
            while j < total {
                let t = lines[j].trim();
                if t.is_empty() {
                    break;
                }
                if j == start + 1 && is_setext_underline(t) {
                    j += 1;
                    break;
                }
                if starts_block_boundary(&lines, j, t) {
                    break;
                }
                j += 1;
            }
            (j - 1, clean_excerpt(lines[start]))
        };

        blocks.push(MarkdownBlock {
            start_line: start + 1,
            end_line: end + 1,
            excerpt,
            raw: lines[start..=end].join("\n"),
        });
        i = end + 1;
    }
    blocks
}

fn plain_line_match(part: &str, needle: &str) -> bool {
    if part.contains(needle) {
        return true;
    }
    let stripped: String = part
        .chars()
        .filter(|&c| !matches!(c, '*' | '`' | '_'))
        .collect();
    stripped.contains(needle)
}

/// Distributes `marks` across `parts`, preserving single-part occurrence tracking and enabling
/// `spans_parts` highlighting for quotes that cross Markdown block boundaries.
pub(super) fn marks_for_parts<T: AsRef<str>>(
    marks: &AnnotationMarks,
    parts: &[T],
) -> Vec<AnnotationMarks> {
    let mut per_part: Vec<Vec<AnnotationMark>> = marks_in_parts(marks, parts)
        .into_iter()
        .map(|part| (*part.marks).clone())
        .collect();
    for mark in marks.marks.iter() {
        let quote = mark.quote.trim();
        if quote.is_empty() || !quote.contains('\n') || !places_in_parts(parts, quote).is_empty() {
            continue;
        }
        let lines: Vec<&str> = quote
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        if lines.len() < 2 {
            continue;
        }
        for (idx, part) in parts.iter().enumerate() {
            if lines
                .iter()
                .any(|line| plain_line_match(part.as_ref(), line))
            {
                per_part[idx].push(AnnotationMark {
                    spans_parts: true,
                    ..mark.clone()
                });
            }
        }
    }
    per_part
        .into_iter()
        .map(|local| AnnotationMarks {
            marks: Arc::new(local),
            on_click: Arc::clone(&marks.on_click),
        })
        .collect()
}
