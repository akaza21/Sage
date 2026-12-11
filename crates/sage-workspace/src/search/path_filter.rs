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

pub(super) fn path_is_admitted(path: &str, includes: &[String], excludes: &[String]) -> bool {
    (includes.is_empty()
        || includes
            .iter()
            .any(|pattern| path_glob_matches(pattern, path)))
        && !excludes
            .iter()
            .any(|pattern| path_glob_matches(pattern, path))
}

fn invalid_filter(reason: &str) -> AppError {
    AppError::InvalidRequest(format!("workspace search path filter {reason}"))
}
