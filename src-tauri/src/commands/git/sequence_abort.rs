use tauri::State;

use super::repository_mutation_common::{GitCommandLabels, run_git_root_command};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositorySequenceAbortRequest,
    GitRepositorySequenceAbortResult,
};

const LABELS: GitCommandLabels<'static> = GitCommandLabels::same("Git abort", "abort");

#[tauri::command]
pub(crate) async fn abort_git_in_progress(
    state: State<'_, AppState>,
    request: GitRepositorySequenceAbortRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositorySequenceAbortResult, GitFileMutationCommandError> {
    run_git_root_command(
        &state,
        request,
        expected_transition_epoch,
        &LABELS,
        sage_git::public_error::sequence_abort,
        |ws, ()| async move { sage_git::sequence_abort::abort_in_progress(&ws).await },
    )
    .await
}
