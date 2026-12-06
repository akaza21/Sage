use sage_core::error::{AppError, AppResult};
use tauri::State;

use crate::repository_mutation_common::{
    GitCommandLabels, admit_root, check_root_identity, command_error, effect_unknown_error,
};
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
pub async fn abort_git_in_progress(
    state: State<'_, AppState>,
    request: GitRepositorySequenceAbortRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositorySequenceAbortResult, GitFileMutationCommandError> {
    abort_git_in_progress_inner(&state, request, expected_transition_epoch)
        .await
        .map_err(abort_command_error)
}

fn abort_command_error(error: AppError) -> GitFileMutationCommandError {
    command_error(error, sage_git::public_error::sequence_abort)
}

async fn abort_git_in_progress_inner(
    state: &AppState,
    request: GitRepositorySequenceAbortRequest,
    expected_transition_epoch: u64,
) -> AppResult<GitRepositorySequenceAbortResult> {
    check_root_identity(&request.project_id, &request.root_id, &LABELS)?;
    let admitted = admit_root(
        state,
        &request.project_id,
        &request.root_id,
        expected_transition_epoch,
        &LABELS,
    )
    .await?;
    let error = effect_unknown_error(
        sage_git::sequence_abort::abort_in_progress(&admitted.workspace).await,
        &LABELS,
    )?;
    Ok(GitRepositorySequenceAbortResult {
        project_id: request.project_id,
        root_id: request.root_id,
        transition_epoch: *admitted.transition_epoch,
        repositories: sage_git::index_status::index_project_status(admitted.repository_roots).await,
        error,
    })
}
