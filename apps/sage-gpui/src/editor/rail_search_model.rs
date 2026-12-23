//! Pure workspace search grouping, filename-first path formatting, match highlighting,
//! and document jump-target resolution for the Editor Search rail (`S-23`).

use std::collections::HashMap;
use std::ops::Range;

use sage_domain::resource::ResourceRef;
use sage_workspace::search::replace::{ReplaceSpec, Replacer};

use crate::runtime::SearchHit;

/// Search query and matching flags captured when a workspace search runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchQueryOptions {
    pub query: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub use_regex: bool,
}

/// Target line and optional query options for jumping into a `CodeTabView` with highlight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchJumpTarget {
    pub line: usize,
    pub query: Option<SearchQueryOptions>,
}

/// All workspace search hits belonging to a single file, formatted filename-first.
#[derive(Debug, Clone)]
pub struct SearchFileGroup {
    pub key: String,
    pub resource: ResourceRef,
    pub file_name: String,
    pub dir_path: String,
    pub matches: Vec<SearchHit>,
}

/// Splits a repo-relative path into `(file_name, parent_dir)`.
pub fn split_file_name_and_dir(relative_path: &str) -> (&str, &str) {
    let normalized = relative_path.trim_matches('/');
    match normalized.rsplit_once('/') {
        Some((dir, file)) => (file, dir),
        None => (normalized, ""),
    }
}

/// Groups flat workspace search hits by file in deterministic encounter order.
pub fn group_search_hits(hits: &[SearchHit]) -> Vec<SearchFileGroup> {
    let mut index_by_key: HashMap<String, usize> = HashMap::new();
    let mut groups: Vec<SearchFileGroup> = Vec::new();

    for hit in hits {
        let key = format!("{}:{}", hit.resource.root_id, hit.resource.relative_path);
        if let Some(&idx) = index_by_key.get(&key) {
            groups[idx].matches.push(hit.clone());
        } else {
            let (file_name, dir_path) = split_file_name_and_dir(&hit.resource.relative_path);
            let idx = groups.len();
            index_by_key.insert(key.clone(), idx);
            groups.push(SearchFileGroup {
                key,
                resource: hit.resource.clone(),
                file_name: file_name.to_owned(),
                dir_path: dir_path.to_owned(),
                matches: vec![hit.clone()],
            });
        }
    }

    groups
}

/// Finds the first matching UTF-8 byte range inside `line` according to `opts`.
pub fn find_match_byte_range(line: &str, opts: &SearchQueryOptions) -> Option<Range<usize>> {
    let spec = ReplaceSpec {
        query: opts.query.clone(),
        replacement: String::new(),
        case_sensitive: opts.case_sensitive,
        whole_word: opts.whole_word,
        use_regex: opts.use_regex,
        preserve_case: false,
    };
    Replacer::new(&spec).ok()?.matches(line, 1).pop()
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
    if let Some(opts) = &target.query
        && let Some(rel) = find_match_byte_range(line_text, opts)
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
