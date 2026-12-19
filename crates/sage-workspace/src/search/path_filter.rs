use sage_core::error::{AppError, AppResult};

use crate::path_glob::{path_glob_matches, valid_path_glob};

use super::types::{MAX_SEARCH_FILTER_BYTES, MAX_SEARCH_FILTER_PATTERNS};

pub(super) fn validate_patterns(includes: &[String], excludes: &[String]) -> AppResult<()> {
    if includes.len() > MAX_SEARCH_FILTER_PATTERNS || excludes.len() > MAX_SEARCH_FILTER_PATTERNS {
        return Err(invalid_filter("has too many patterns"));
    }
    let total_bytes = includes
        .iter()
        .chain(excludes)
        .map(String::len)
        .sum::<usize>();
    if total_bytes > MAX_SEARCH_FILTER_BYTES {
        return Err(invalid_filter("exceeds the total byte limit"));
    }
    for pattern in includes.iter().chain(excludes) {
        if !valid_path_glob(pattern) {
            return Err(invalid_filter("contains an invalid pattern"));
        }
    }
    Ok(())
}

/// A pattern admits a file when it matches the file's path or one of its
/// folders, so `apps` and `apps/**` both reach everything under `apps/`.
pub(super) fn path_is_admitted(path: &str, includes: &[String], excludes: &[String]) -> bool {
    (includes.is_empty()
        || includes
            .iter()
            .any(|pattern| matches_path_or_folder(pattern, path)))
        && !excludes
            .iter()
            .any(|pattern| matches_path_or_folder(pattern, path))
}

/// A directory is pruned when an exclude pattern already matches it (or an
/// ancestor) or when no include pattern can match it or any descendant.
/// Unanchored patterns (`**/apps/**`) still traverse sibling folders to keep
/// VS Code glob parity; root-anchored patterns (`./apps/**` -> `apps/**`) prune.
/// Patterns containing brace characters (`{`/`}`) are never pruned so any future
/// brace-alternation extension cannot drop valid subtrees.
pub(super) fn directory_is_admitted(path: &str, includes: &[String], excludes: &[String]) -> bool {
    if excludes
        .iter()
        .any(|pattern| !has_brace(pattern) && matches_path_or_folder(pattern, path))
    {
        return false;
    }
    includes.is_empty()
        || includes
            .iter()
            .any(|pattern| include_may_match_directory(pattern, path))
}

fn include_may_match_directory(pattern: &str, path: &str) -> bool {
    // Assumes `path_glob` has whole-segment `**` and no brace alternation;
    // bail out conservatively if `{` or `}` appears.
    if pattern == "**"
        || pattern.starts_with("**/")
        || has_brace(pattern)
        || matches_path_or_folder(pattern, path)
    {
        return true;
    }
    pattern
        .match_indices('/')
        .any(|(end, _)| path_glob_matches(&pattern[..end], path))
}

fn has_brace(pattern: &str) -> bool {
    pattern.contains(['{', '}'])
}

fn matches_path_or_folder(pattern: &str, path: &str) -> bool {
    let mut ends = path.match_indices('/').map(|(end, _)| end);
    path_glob_matches(pattern, path) || ends.any(|end| path_glob_matches(pattern, &path[..end]))
}

/// Splits the Search panel's comma-separated `files to include` and `files to
/// exclude` fields into `(includes, excludes)` globs. `!pattern` moves a
/// pattern to the other list. As in VS Code, a pattern matches at any depth
/// (`tests/**` becomes `**/tests/**`) unless `./` or `/` anchors it to the root.
pub fn search_globs(include_field: &str, exclude_field: &str) -> (Vec<String>, Vec<String>) {
    let (mut includes, mut excludes) = (Vec::new(), Vec::new());
    for (field, is_exclude_field) in [(include_field, false), (exclude_field, true)] {
        for raw in field.split(',').map(str::trim) {
            let (negated, raw) = raw
                .strip_prefix('!')
                .map_or((false, raw), |rest| (true, rest.trim()));
            let raw = raw.replace('\\', "/");
            let anchored = raw.starts_with("./") || raw.starts_with('/');
            let pattern = raw.trim_start_matches("./").trim_matches('/');
            if pattern.is_empty() {
                continue;
            }
            let pattern = if anchored || pattern.starts_with("**") {
                pattern.to_owned()
            } else {
                format!("**/{pattern}")
            };
            if negated != is_exclude_field {
                &mut excludes
            } else {
                &mut includes
            }
            .push(pattern);
        }
    }
    (includes, excludes)
}

fn invalid_filter(reason: &str) -> AppError {
    AppError::InvalidRequest(format!("workspace search path filter {reason}"))
}
