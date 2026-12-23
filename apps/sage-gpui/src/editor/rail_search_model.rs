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

fn line_matcher(opts: &SearchQueryOptions) -> Option<Replacer> {
    let spec = ReplaceSpec {
        query: opts.query.clone(),
        replacement: String::new(),
        case_sensitive: opts.case_sensitive,
        whole_word: opts.whole_word,
        use_regex: opts.use_regex,
        preserve_case: false,
    };
    Replacer::new(&spec).ok()
}

/// Finds the first matching UTF-8 byte range inside `line` according to `opts`.
pub fn find_match_byte_range(line: &str, opts: &SearchQueryOptions) -> Option<Range<usize>> {
    line_matcher(opts)?.matches(line, 1).pop()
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
    if let Some(matcher) = target.query.as_ref().and_then(line_matcher) {
        let last = lines.len().saturating_sub(1);
        let near = wanted.min(last);
        let nearest = (0..=last).flat_map(|away| [near.checked_sub(away), Some(near + away)]);
        for index in nearest.flatten() {
            let Some(line) = lines.get(index) else {
                continue;
            };
            let text = &content[line.clone()];
            if let Some(found) = matcher.matches(text, 1).pop() {
                let column = text[..found.start].chars().count();
                let found = line.start + found.start..line.start + found.end;
                return (index, column, Some(found));
            }
        }
    }
    let line = lines.get(wanted).filter(|line| !line.is_empty());
    (wanted, 0, line.cloned())
}
