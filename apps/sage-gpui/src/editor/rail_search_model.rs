//! Path formatting and jump targets for the Editor Search rail (`S-23`).

use std::ops::Range;

use sage_workspace::search::replace::{ReplaceSpec, Replacer};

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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchJumpTarget {
    pub line: usize,
    pub found: Option<(SearchQueryOptions, u32)>,
}

/// Splits a repo-relative path into `(file_name, parent_dir)`.
pub fn split_file_name_and_dir(relative_path: &str) -> (&str, &str) {
    let normalized = relative_path.trim_matches('/');
    match normalized.rsplit_once('/') {
        Some((dir, file)) => (file, dir),
        None => (normalized, ""),
    }
}

/// Finds the match at the 1-based character `column` of `line`, or the first one when the
/// line has changed since.
pub fn find_match_byte_range(
    line: &str,
    opts: &SearchQueryOptions,
    column: u32,
) -> Option<Range<usize>> {
    let matches = Replacer::new(&opts.replacing_with(""))
        .ok()?
        .matches(line, MAX_SEARCH_MATCHES);
    let start = line
        .char_indices()
        .nth(column.saturating_sub(1) as usize)
        .map(|(byte, _)| byte);
    let exact = matches.iter().find(|found| Some(found.start) == start);
    exact.or(matches.first()).cloned()
}

/// Resolves a jump target inside full document `content` into `(zero_based_line, zero_based_col,
/// optional_document_byte_range)` for cursor placement and editor highlight decoration.
pub fn resolve_jump_in_document(
    content: &str,
    target: &SearchJumpTarget,
) -> (usize, usize, Option<Range<usize>>) {
    let target_line_idx = target.line.saturating_sub(1);
    let mut line_start = 0usize;
    let mut found_line: Option<(usize, usize)> = None;

    for (idx, segment) in content.split_inclusive('\n').enumerate() {
        if idx == target_line_idx {
            let trimmed_len = segment
                .strip_suffix('\n')
                .map_or(segment, |s| s.strip_suffix('\r').unwrap_or(s))
                .len();
            found_line = Some((line_start, line_start + trimmed_len));
            break;
        }
        line_start += segment.len();
    }

    let Some((start, end)) = found_line else {
        return (target_line_idx, 0, None);
    };
    let line_text = &content[start..end];
    if let Some((opts, column)) = &target.found
        && let Some(rel) = find_match_byte_range(line_text, opts, *column)
    {
        let col = line_text[..rel.start].chars().count();
        return (
            target_line_idx,
            col,
            Some((start + rel.start)..(start + rel.end)),
        );
    }

    let fallback_range = (start < end).then_some(start..end);
    (target_line_idx, 0, fallback_range)
}
