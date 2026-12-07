use tauri::State;

use super::repository_mutation_common::{GitCommandLabels, run_git_root_command};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryRevertContinueRequest,
    GitRepositoryRevertContinueResult,
};

const LABELS: GitCommandLabels<'static> =
    GitCommandLabels::new("Continue revert", "revert continue", "revert");

#[tauri::command]
pub(crate) async fn continue_git_revert(
    state: State<'_, AppState>,
    request: GitRepositoryRevertContinueRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryRevertContinueResult, GitFileMutationCommandError> {
    run_git_root_command(
        &state,
        request,
        expected_transition_epoch,
        &LABELS,
        sage_git::public_error::revert,
        |ws, ()| async move { sage_git::revert::continue_revert(&ws).await },
    )
    .await
}
