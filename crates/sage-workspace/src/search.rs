use sage_core::error::{AppError, AppResult};

use crate::Workspace;

mod classify;
mod contained_dir;
mod contained_file;
mod control;
mod engine;
mod engine_walk;
mod file_prefetch;
mod file_scan;
mod flat_scan;
#[cfg(test)]
mod listing_deadline_tests;
mod literal_match;
mod path_filter;
mod preview;
pub mod replace;
pub mod types;

pub use contained_file::handle_contract_relative;
pub use control::{SearchCancelledFuture, SearchControl};
pub use path_filter::search_globs;
pub use types::{SearchLimitReason, WorkspaceSearchMatch, WorkspaceSearchOutcome};

/// The Search panel's matching flags and path filters.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WorkspaceSearchOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub use_regex: bool,
    /// Engine globs, as `search_globs` builds them from the panel's fields.
    pub include_patterns: Vec<String>,
    pub exclude_patterns: Vec<String>,
    /// Also search what `files.exclude`, `.gitignore`, `.ignore` and Git's
    /// exclude files exclude ("Use exclude settings and ignore files" off).
    pub include_ignored: bool,
    pub rules: SearchRules,
}

/// What the saved settings leave out of a search.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SearchRules {
    pub use_ignore_files: bool,
    pub files_exclude: Vec<String>,
}

impl Default for SearchRules {
    fn default() -> Self {
        Self {
            use_ignore_files: true,
            files_exclude: crate::path_glob::default_files_exclude(),
        }
    }
}

pub(crate) fn interactive_engine(control: &SearchControl) -> engine::SearchEngine {
    let mut engine = engine::SearchEngine::new(types::SearchLimits::default())
        .with_global_excludes(crate::ignore_rules::global_excludes_path());
    engine.control = control.clone();
    engine
}

/// Multi-root search backed by the parallel prefetched `SearchEngine`: every
/// match, at most `types::MAX_SEARCH_RESULTS`, and
/// `truncated` when a limit stopped it. `control` reports the live match count
/// and cancels; a cancelled search returns `AppError::TaskInterrupted`.
pub fn search_workspaces(
    workspaces: &[Workspace],
    query: &str,
    options: &WorkspaceSearchOptions,
    control: &SearchControl,
) -> AppResult<(Vec<WorkspaceSearchMatch>, bool)> {
    let outcome = search_workspaces_detailed(workspaces, query, options, control)?;
    Ok((outcome.matches, outcome.truncated))
}

/// Multi-root search returning matches, truncation flag, and the exact
/// `SearchLimitReason` when a limit stopped the search.
pub fn search_workspaces_detailed(
    workspaces: &[Workspace],
    query: &str,
    options: &WorkspaceSearchOptions,
    control: &SearchControl,
) -> AppResult<WorkspaceSearchOutcome> {
    search_workspaces_with_outcome(workspaces, query, options, &interactive_engine(control))
}

#[doc(hidden)]
pub fn search_workspaces_with_byte_budget(
    workspaces: &[Workspace],
    query: &str,
    options: &WorkspaceSearchOptions,
    control: &SearchControl,
    max_total_bytes: u64,
) -> AppResult<WorkspaceSearchOutcome> {
    let mut engine = interactive_engine(control);
    engine.limits.max_total_bytes = max_total_bytes.min(types::MAX_SEARCH_TOTAL_BYTES);
    search_workspaces_with_outcome(workspaces, query, options, &engine)
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "used by listing_deadline_tests")
)]
pub(crate) fn search_workspaces_with(
    workspaces: &[Workspace],
    query: &str,
    options: &WorkspaceSearchOptions,
    engine: &engine::SearchEngine,
) -> AppResult<(Vec<WorkspaceSearchMatch>, bool)> {
    let outcome = search_workspaces_with_outcome(workspaces, query, options, engine)?;
    Ok((outcome.matches, outcome.truncated))
}

pub(crate) fn search_workspaces_with_outcome(
    workspaces: &[Workspace],
    query: &str,
    options: &WorkspaceSearchOptions,
    engine: &engine::SearchEngine,
) -> AppResult<WorkspaceSearchOutcome> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(WorkspaceSearchOutcome {
            matches: Vec::new(),
            truncated: false,
            limit_reason: None,
        });
    }
    let outcome = engine.search(query, options, workspaces)?;
    engine.control.note_matches(outcome.matches.len());
    if engine.control.is_cancelled() {
        return Err(AppError::TaskInterrupted(
            "workspace search was cancelled".into(),
        ));
    }
    Ok(outcome)
}
