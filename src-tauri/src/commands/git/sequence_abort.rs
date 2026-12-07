use tauri::State;

use super::repository_mutation_common::{GitCommandLabels, command_error, run_on_admitted_root};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositorySequenceAbortRequest,
    GitRepositorySequenceAbortResult,
};

const LABELS: GitCommandLabels<'static> = GitCommandLabels {
    subject: "Git abort",
    requested: "Git abort",
    outcome: "abort",
};

#[tauri::command]
pub(crate) async fn abort_git_in_progress(
    state: State<'_, AppState>,
    request: GitRepositorySequenceAbortRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositorySequenceAbortResult, GitFileMutationCommandError> {
    let GitRepositorySequenceAbortRequest {
        project_id,
        root_id,
    } = request;
    run_on_admitted_root(
        &state,
        project_id,
        root_id,
        expected_transition_epoch,
        &LABELS,
        move |workspace| async move { sage_git::sequence_abort::abort_in_progress(&workspace).await },
    )
    .await
    .map_err(|error| command_error(error, sage_git::public_error::sequence_abort))
}
