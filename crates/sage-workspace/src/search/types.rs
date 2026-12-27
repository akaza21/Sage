use std::{ops::Range, time::Duration};

use sage_core::error::{AppError, AppResult};
use sage_domain::resource::ResourceRef;

use super::{WorkspaceSearchOptions, path_filter::validate_patterns};
use crate::{
    file_walk::MAX_WORKSPACE_FILES,
    path_glob::{MAX_GLOBS, valid_path_glob},
};

pub(crate) const MAX_QUERY_BYTES: usize = 512;
pub const MAX_SEARCH_RESULTS: usize = 500;
pub(crate) const MAX_SEARCH_FILES: u64 = MAX_WORKSPACE_FILES;
pub const MAX_SEARCH_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_SEARCH_FILE_BYTES: u64 = 2 * 1024 * 1024;
pub(crate) const MAX_SEARCH_ENTRIES: u64 = MAX_WORKSPACE_FILES;
pub(crate) const MAX_SEARCH_DEPTH: usize = 32;
pub(crate) const MAX_SEARCH_PREVIEW_CHARS: usize = 240;
pub(crate) const MAX_RESOURCE_PATH_BYTES: usize = 16 * 1024;
pub const MAX_SEARCH_DURATION: Duration = Duration::from_secs(10);
pub(crate) const MAX_SEARCH_FILTER_PATTERNS: usize = 16;
pub(crate) const MAX_SEARCH_FILTER_BYTES: usize = 2 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchLimitReason {
    Bytes,
    Time,
    Results,
    Files,
    FileSize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceSearchOutcome {
    pub matches: Vec<WorkspaceSearchMatch>,
    pub truncated: bool,
    pub limit_reason: Option<SearchLimitReason>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WorkspaceSearchMatch {
    pub resource: ResourceRef,
    pub line_number: u32,
    pub column_number: u32,
    pub preview: String,
    pub preview_match: Range<usize>,
    pub fingerprint: String,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct SearchLimits {
    pub(crate) max_results: usize,
    pub(crate) max_files: u64,
    pub(crate) max_total_bytes: u64,
    pub(crate) max_file_bytes: u64,
    pub(crate) max_entries: u64,
    pub(crate) max_depth: usize,
    pub(crate) max_preview_chars: usize,
    pub(crate) max_duration: Duration,
}

impl Default for SearchLimits {
    fn default() -> Self {
        Self {
            max_results: MAX_SEARCH_RESULTS,
            max_files: MAX_SEARCH_FILES,
            max_total_bytes: MAX_SEARCH_TOTAL_BYTES,
            max_file_bytes: MAX_SEARCH_FILE_BYTES,
            max_entries: MAX_SEARCH_ENTRIES,
            max_depth: MAX_SEARCH_DEPTH,
            max_preview_chars: MAX_SEARCH_PREVIEW_CHARS,
            max_duration: MAX_SEARCH_DURATION,
        }
    }
}

pub(super) fn validate_search(query: &str, options: &WorkspaceSearchOptions) -> AppResult<()> {
    if query.len() > MAX_QUERY_BYTES {
        return Err(AppError::ResourceLimit(format!(
            "workspace search query exceeds the {MAX_QUERY_BYTES}-byte limit"
        )));
    }
    validate_patterns(&options.include_patterns, &options.exclude_patterns)?;
    let files_exclude = &options.rules.files_exclude;
    if !options.include_ignored
        && (files_exclude.len() > MAX_GLOBS
            || !files_exclude.iter().all(|pattern| valid_path_glob(pattern)))
    {
        return Err(AppError::InvalidRequest(
            "workspace search files.exclude patterns are invalid".into(),
        ));
    }
    Ok(())
}

pub(super) fn contract_join(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.into()
    } else {
        format!("{parent}/{name}")
    }
}
