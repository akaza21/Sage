use tauri::State;

use super::repository_mutation_common::{GitCommandLabels, run_git_root_command};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryRebaseContinueRequest,
    GitRepositoryRebaseContinueResult,
};

const LABELS: GitCommandLabels<'static> =
    GitCommandLabels::new("Continue rebase", "rebase continue", "rebase");

#[tauri::command]
pub(crate) async fn continue_git_rebase(
    state: State<'_, AppState>,
    request: GitRepositoryRebaseContinueRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryRebaseContinueResult, GitFileMutationCommandError> {
    run_git_root_command(
        &state,
        request,
        expected_transition_epoch,
        &LABELS,
        sage_git::public_error::rebase,
        |ws, ()| async move { sage_git::conflict::continue_rebase(&ws).await },
    )
    .await
}
