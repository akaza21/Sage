use tauri::State;

use super::repository_mutation_common::{checkout_command_error, run_git_checkout};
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
    run_git_checkout(
        &state,
        request,
        expected_transition_epoch,
        std::future::ready(()),
    )
    .await
    .map_err(checkout_command_error)
}

#[cfg(test)]
mod tests;
