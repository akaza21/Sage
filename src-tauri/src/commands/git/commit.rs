use tauri::State;

use super::repository_mutation_common::{commit_command_error, commit_git_repository_inner};
#[cfg(test)]
use super::repository_mutation_common::{
    commit_git_repository_inner_with_policy_override, commit_git_repository_inner_with_timeout,
};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryCommitRequest, GitRepositoryCommitResult,
};

#[tauri::command]
pub(crate) async fn commit_git_repository(
    state: State<'_, AppState>,
    request: GitRepositoryCommitRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryCommitResult, GitFileMutationCommandError> {
    commit_git_repository_inner(&state, request, expected_transition_epoch)
        .await
        .map_err(commit_command_error)
}

#[cfg(test)]
mod tests;
