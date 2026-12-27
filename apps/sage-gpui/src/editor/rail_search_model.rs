//! Path formatting and jump targets for the Editor Search rail (`S-23`).

use std::ops::Range;
use std::sync::atomic::AtomicBool;

use gpui_component::{Rope, RopeExt as _};
use lsp_types::Position;
use sage_core::error::AppResult;
use sage_workspace::MAX_EDITABLE_BYTES;
use sage_workspace::search::replace::{ReplaceSpec, ReplacedText, Replacer};

use crate::runtime::MAX_SEARCH_MATCHES;

/// Search query and matching flags captured when a workspace search runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchQueryOptions {
    pub query: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub use_regex: bool,
}

impl SearchQueryOptions {
    pub fn replacing_with(&self, replacement: impl Into<String>) -> ReplaceSpec {
        ReplaceSpec {
            query: self.query.clone(),
            replacement: replacement.into(),
            case_sensitive: self.case_sensitive,
            whole_word: self.whole_word,
            use_regex: self.use_regex,
            preserve_case: false,
        }
    }
}

/// Target line, and the query and column of the match to mark there, for `CodeTabView`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchJumpTarget {
    pub line: usize,
    pub utf16_column: u32,
    pub found: Option<(SearchQueryOptions, u32)>,
    pub leaves_keyboard: bool,
}

impl From<Position> for SearchJumpTarget {
    fn from(position: Position) -> Self {
        Self {
            line: position.line as usize + 1,
            utf16_column: position.character,
            ..Default::default()
        }
    }
}

/// Splits a repo-relative path into `(file_name, parent_dir)`.
pub fn split_file_name_and_dir(relative_path: &str) -> (&str, &str) {
    let normalized = relative_path.trim_matches('/');
    match normalized.rsplit_once('/') {
        Some((dir, file)) => (file, dir),
        None => (normalized, ""),
    }
}

fn match_near(matcher: &Replacer, line: &str, column: usize) -> Option<Range<usize>> {
    let start = line.char_indices().nth(column).map(|(byte, _)| byte);
    let matches = matcher.matches(line, MAX_SEARCH_MATCHES);
    let exact = matches.iter().find(|found| Some(found.start) == start);
    exact.or(matches.first()).cloned()
}

/// Resolves a jump target inside full document `content` into `(zero_based_line, zero_based_col,
/// optional_document_byte_range)` for cursor placement and editor highlight decoration. The
/// nearest line with the query wins, because unsaved edits move the lines of a saved result.
pub fn resolve_jump_in_document(
    content: &str,
    target: &SearchJumpTarget,
) -> (usize, usize, Option<Range<usize>>) {
    let wanted = target.line.saturating_sub(1);
    let mut end = 0;
    let lines: Vec<Range<usize>> = content
        .split_inclusive('\n')
        .map(|segment| {
            let start = end;
            end += segment.len();
            let text = segment.strip_suffix('\n').unwrap_or(segment);
            start..start + text.strip_suffix('\r').unwrap_or(text).len()
        })
        .collect();
    let found = target.found.as_ref();
    let matcher = found.and_then(|(query, column)| {
        let matcher = Replacer::new(&query.replacing_with("")).ok()?;
        Some((matcher, column.saturating_sub(1) as usize))
    });
    if let Some((matcher, column)) = matcher {
        let last = lines.len().saturating_sub(1);
        let near = wanted.min(last);
        let nearest = (0..=last).flat_map(|away| [near.checked_sub(away), Some(near + away)]);
        for index in nearest.flatten() {
            let Some(line) = lines.get(index) else {
                continue;
            };
            let text = &content[line.clone()];
            if let Some(found) = match_near(&matcher, text, column) {
                let column = text[..found.start].chars().count();
                let found = line.start + found.start..line.start + found.end;
                return (index, column, Some(found));
            }
        }
    }
    let line = lines.get(wanted).filter(|line| !line.is_empty());
    (wanted, 0, line.cloned())
}

pub(super) fn find_in_rope(
    text: &Rope,
    spec: &ReplaceSpec,
    limit: usize,
    cancel: &AtomicBool,
) -> AppResult<Option<Vec<Range<usize>>>> {
    if spec.query.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let replacer = Replacer::keeping_spaces(spec)?;
    let mut ranges = Vec::new();
    let mut line_buf = String::new();
    let mut line_start = 0;
    for slice in text.iter_lines() {
        if ranges.len() >= limit {
            break;
        }
        line_buf.clear();
        for chunk in slice.chunks() {
            line_buf.push_str(chunk);
        }
        if !replacer.push_line_matches(&line_buf, line_start, limit, cancel, &mut ranges) {
            return Ok(None);
        }
        line_start += slice.len() + 1;
    }
    Ok(Some(ranges))
}

pub(super) fn replace_all_in_rope(text: &Rope, spec: &ReplaceSpec) -> AppResult<ReplacedText> {
    let replacer = Replacer::keeping_spaces(spec)?;
    let max_bytes = MAX_EDITABLE_BYTES as usize;
    let mut output = replacer.start_replace(text.len(), max_bytes);
    let mut line_buf = String::new();
    for (index, slice) in text.iter_lines().enumerate() {
        line_buf.clear();
        for chunk in slice.chunks() {
            line_buf.push_str(chunk);
        }
        replacer.replace_next_line(&line_buf, index, index > 0, max_bytes, &mut output)?;
    }
    Ok(output)
}
