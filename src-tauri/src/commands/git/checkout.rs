use tauri::State;

#[cfg(test)]
use super::repository_mutation_common::checkout_git_local_branch_with;
use super::repository_mutation_common::{checkout_command_error, checkout_git_local_branch_inner};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryCheckoutRequest, GitRepositoryCheckoutResult,
};

#[tauri::command]
pub(crate) async fn checkout_git_local_branch(
    state: State<'_, AppState>,
    request: GitRepositoryCheckoutRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryCheckoutResult, GitFileMutationCommandError> {
    checkout_git_local_branch_inner(&state, request, expected_transition_epoch)
        .await
        .map_err(checkout_command_error)
}

#[cfg(test)]
mod tests;
