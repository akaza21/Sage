use std::time::Duration;

mod contained_file;
mod control;
mod engine;
mod engine_continue;
mod engine_walk;
mod file_prefetch;
mod file_scan;
pub mod helper_process;
pub mod helper_protocol;
#[cfg(test)]
mod listing_deadline_tests;
mod literal_match;
mod path_filter;
pub mod replace;
pub mod types;

pub use contained_file::handle_contract_relative;
pub use control::SearchControl;
pub use path_filter::search_globs;
pub use types::WorkspaceSearchMatch;

/// The Search panel's matching flags and path filters.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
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
#[derive(Debug, Clone, PartialEq, Eq)]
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

/// Bounded interactive wall-clock cap for in-process editor search.
/// Out-of-process helper requests keep `types::MAX_SEARCH_DURATION`.
pub(crate) const INTERACTIVE_SEARCH_DURATION: Duration = Duration::from_secs(10);

pub(crate) fn interactive_search_limits() -> types::SearchLimits {
    types::SearchLimits {
        max_duration: INTERACTIVE_SEARCH_DURATION,
        ..types::SearchLimits::default()
    }
}

pub(crate) fn interactive_engine(control: &SearchControl) -> engine::SearchEngine {
    let mut engine = engine::SearchEngine::new(interactive_search_limits())
        .with_global_excludes(crate::ignore_rules::global_excludes_path());
    engine.control = control.clone();
    engine
}

/// Multi-root search backed by the parallel prefetched `SearchEngine`: every
/// match, at most `types::MAX_SEARCH_RESULTS`, and
/// `truncated` when a limit stopped it. `control` reports the live match count
/// and cancels; a cancelled search returns `AppError::TaskInterrupted`.
pub fn search_workspaces(
    project_id: &str,
    workspaces: Vec<crate::Workspace>,
    query: &str,
    options: &WorkspaceSearchOptions,
    control: &SearchControl,
) -> sage_core::error::AppResult<(Vec<WorkspaceSearchMatch>, bool)> {
    let engine = interactive_engine(control);
    search_workspaces_with(project_id, workspaces, query, options, &engine)
}

pub(crate) fn search_workspaces_with(
    project_id: &str,
    workspaces: Vec<crate::Workspace>,
    query: &str,
    options: &WorkspaceSearchOptions,
    engine: &engine::SearchEngine,
) -> sage_core::error::AppResult<(Vec<WorkspaceSearchMatch>, bool)> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok((Vec::new(), false));
    }
    let request = types::WorkspaceSearchRequest {
        request_id: "gpui-search".into(),
        project_id: project_id.into(),
        expected_transition_epoch: 0,
        index_generation: 0,
        continuation_token: None,
        query: trimmed.into(),
        case_sensitive: options.case_sensitive,
        whole_word: options.whole_word,
        use_regex: options.use_regex,
        include_patterns: options.include_patterns.clone(),
        exclude_patterns: options.exclude_patterns.clone(),
        use_ignore_files: options.rules.use_ignore_files && !options.include_ignored,
        files_exclude: Some(if options.include_ignored {
            Vec::new()
        } else {
            options.rules.files_exclude.clone()
        }),
    };
    let roots = workspaces
        .into_iter()
        .map(|ws| {
            let root_id = ws.root_id().to_owned();
            let root_name = ws
                .root()
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&root_id)
                .to_owned();
            types::SearchRoot {
                root_id,
                root_name,
                source: types::SearchRootSource::Available(ws),
            }
        })
        .collect();
    let response = engine.search(request, roots)?;
    engine.control.note_matches(response.matches.len());
    if engine.control.is_cancelled() {
        return Err(sage_core::error::AppError::TaskInterrupted(
            "workspace search was cancelled".into(),
        ));
    }
    Ok((response.matches, response.truncated))
}

/// Test-only requests, for this crate's tests and the app's search command
/// tests.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use sage_core::error::AppResult;

    use super::{
        helper_protocol::HelperRequest,
        types::{WorkspaceSearchRequest, WorkspaceSearchResponse},
    };

    /// Runs a helper request in this process, as the helper would.
    pub fn execute(request: HelperRequest) -> AppResult<WorkspaceSearchResponse> {
        super::helper_protocol::execute(request)
    }

    pub fn request(query: &str) -> WorkspaceSearchRequest {
        WorkspaceSearchRequest {
            request_id: "request-test".into(),
            project_id: "project-test".into(),
            expected_transition_epoch: 0,
            index_generation: 0,
            continuation_token: None,
            query: query.into(),
            case_sensitive: false,
            whole_word: false,
            use_regex: false,
            include_patterns: Vec::new(),
            exclude_patterns: Vec::new(),
            use_ignore_files: true,
            files_exclude: None,
        }
    }
}
