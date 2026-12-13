//! Pure workspace search grouping, filename-first path formatting, match highlighting,
//! and document jump-target resolution for the Editor Search rail (`S-23`).

use std::collections::HashMap;
use std::ops::Range;

use sage_domain::resource::ResourceRef;
use sage_workspace::search::replace::{MatchPosition, ReplaceSpec, Replacer};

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

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn satisfies_whole_word(text: &str, start: usize, end: usize) -> bool {
    let before_ok = text[..start]
        .chars()
        .next_back()
        .is_none_or(|c| !is_word_char(c));
    let after_ok = text[end..].chars().next().is_none_or(|c| !is_word_char(c));
    before_ok && after_ok
}

/// Finds the first matching UTF-8 byte range inside `line` according to `opts`.
pub fn find_match_byte_range(line: &str, opts: &SearchQueryOptions) -> Option<Range<usize>> {
    let query = opts.query.trim();
    if query.is_empty() || line.is_empty() {
        return None;
    }
    if opts.use_regex {
        let marker = "\x1f";
        if line.contains(marker) {
            return None;
        }
        let mark_replacer = Replacer::new(&ReplaceSpec {
            query: query.to_owned(),
            replacement: marker.to_owned(),
            case_sensitive: opts.case_sensitive,
            whole_word: opts.whole_word,
            use_regex: true,
            preserve_case: false,
        })
        .ok()?;
        let marked = mark_replacer.replace(line, None, 0, line.len() + 64).ok()?;
        let start = marked.content.find(marker)?;
        if !line.is_char_boundary(start) {
            return None;
        }
        let col_one_based = line[..start].chars().count() as u32 + 1;
        let del_replacer = Replacer::new(&ReplaceSpec {
            query: query.to_owned(),
            replacement: String::new(),
            case_sensitive: opts.case_sensitive,
            whole_word: opts.whole_word,
            use_regex: true,
            preserve_case: false,
        })
        .ok()?;
        let only_first = del_replacer
            .replace(
                line,
                Some(MatchPosition {
                    line_number: 1,
                    column_number: col_one_based,
                }),
                0,
                line.len() + 64,
            )
            .ok()?;
        let matched_len = line.len().saturating_sub(only_first.content.len());
        let end = start.saturating_add(matched_len);
        return (matched_len > 0 && end <= line.len() && line.is_char_boundary(end))
            .then_some(start..end);
    }

    if opts.case_sensitive {
        let mut offset = 0;
        while let Some(pos) = line[offset..].find(query) {
            let start = offset + pos;
            let end = start + query.len();
            if !opts.whole_word || satisfies_whole_word(line, start, end) {
                return Some(start..end);
            }
            offset = start + line[start..].chars().next().map_or(1, char::len_utf8);
        }
        return None;
    }

    if query.is_ascii() {
        let needle = query.as_bytes();
        let hay = line.as_bytes();
        let nlen = needle.len();
        if nlen > hay.len() {
            return None;
        }
        let first_lo = needle[0].to_ascii_lowercase();
        let first_hi = needle[0].to_ascii_uppercase();
        let limit = hay.len() - nlen;
        let mut i = 0;
        while i <= limit {
            let b = hay[i];
            if (b == first_lo || b == first_hi)
                && hay[i..i + nlen].eq_ignore_ascii_case(needle)
                && line.is_char_boundary(i)
                && line.is_char_boundary(i + nlen)
                && (!opts.whole_word || satisfies_whole_word(line, i, i + nlen))
            {
                return Some(i..i + nlen);
            }
            i += 1;
        }
        return None;
    }

    let lower_line = line.to_lowercase();
    let lower_query = query.to_lowercase();
    if lower_line.len() == line.len() {
        let mut offset = 0;
        while let Some(pos) = lower_line[offset..].find(&lower_query) {
            let start = offset + pos;
            let end = start + lower_query.len();
            if line.is_char_boundary(start)
                && line.is_char_boundary(end)
                && (!opts.whole_word || satisfies_whole_word(line, start, end))
            {
                return Some(start..end);
            }
            offset = start + 1;
            while offset < lower_line.len() && !lower_line.is_char_boundary(offset) {
                offset += 1;
            }
        }
    }
    None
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
