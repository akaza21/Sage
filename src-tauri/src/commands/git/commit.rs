use tauri::State;

use super::repository_mutation_common::{GitCommandLabels, command_error, run_validated_root_op};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryCommitRequest, GitRepositoryCommitResult,
};

const LABELS: GitCommandLabels<'static> = GitCommandLabels::same("Git commit", "commit");

#[tauri::command]
pub(crate) async fn commit_git_repository(
    state: State<'_, AppState>,
    request: GitRepositoryCommitRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryCommitResult, GitFileMutationCommandError> {
    run_validated_root_op(
        &state,
        request,
        expected_transition_epoch,
        &LABELS,
        |message| sage_git::commit::normalize_message(&message),
        |ws, message| async move { sage_git::commit::commit_staged(&ws, &message).await },
    )
    .await
    .map_err(|error| command_error(error, sage_git::public_error::commit))
}

#[cfg(test)]
mod tests;
