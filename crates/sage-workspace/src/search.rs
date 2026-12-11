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
