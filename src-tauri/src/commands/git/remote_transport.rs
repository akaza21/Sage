use tauri::State;

use super::repository_mutation_common::transport_git_remote_inner;
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryRemoteTransportRequest,
    GitRepositoryRemoteTransportResult,
};

#[tauri::command]
pub(crate) async fn fetch_git_remote(
    state: State<'_, AppState>,
    request: GitRepositoryRemoteTransportRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryRemoteTransportResult, GitFileMutationCommandError> {
    transport_git_remote_inner(&state, request, expected_transition_epoch, false).await
}

#[tauri::command]
pub(crate) async fn push_git_remote(
    state: State<'_, AppState>,
    request: GitRepositoryRemoteTransportRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryRemoteTransportResult, GitFileMutationCommandError> {
    transport_git_remote_inner(&state, request, expected_transition_epoch, true).await
}
