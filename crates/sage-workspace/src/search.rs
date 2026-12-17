mod contained_file;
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceSearchHit {
    pub resource: sage_domain::resource::ResourceRef,
    pub line_number: usize,
    pub preview: String,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct WorkspaceSearchOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub use_regex: bool,
}

/// Multi-root `.gitignore`-aware search backed by the parallel prefetched `SearchEngine`.
pub fn search_workspaces(
    project_id: &str,
    workspaces: Vec<crate::Workspace>,
    query: &str,
    options: WorkspaceSearchOptions,
) -> sage_core::error::AppResult<(Vec<WorkspaceSearchHit>, bool)> {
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
        include_patterns: Vec::new(),
        exclude_patterns: Vec::new(),
        use_ignore_files: true,
        files_exclude: None,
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
    let response = engine::SearchEngine::new(types::SearchLimits::default())
        .with_global_excludes(crate::ignore_rules::global_excludes_path())
        .search(request, roots)?;
    let mut hits = Vec::with_capacity(response.matches.len());
    let mut last_line: Option<(String, String, u32)> = None;
    for found in response.matches {
        let key = (
            found.resource.root_id.clone(),
            found.resource.relative_path.clone(),
            found.line_number,
        );
        if last_line.as_ref() == Some(&key) {
            continue;
        }
        last_line = Some(key);
        hits.push(WorkspaceSearchHit {
            resource: found.resource,
            line_number: found.line_number as usize,
            preview: found.preview,
        });
    }
    Ok((hits, response.truncated))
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
