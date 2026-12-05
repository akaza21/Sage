use sage_core::error::{AppError, AppResult};
use tauri::State;

use crate::repository_mutation_common::{
    GitCommandLabels, admit_root, check_root_identity, command_error, effect_unknown_error,
};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryRevertContinueRequest,
    GitRepositoryRevertContinueResult,
};

const LABELS: GitCommandLabels<'static> = GitCommandLabels {
    subject: "Continue revert",
    requested: "revert continue",
    outcome: "revert",
};

#[tauri::command]
pub async fn continue_git_revert(
    state: State<'_, AppState>,
    request: GitRepositoryRevertContinueRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryRevertContinueResult, GitFileMutationCommandError> {
    continue_git_revert_inner(&state, request, expected_transition_epoch)
        .await
        .map_err(revert_command_error)
}

fn revert_command_error(error: AppError) -> GitFileMutationCommandError {
    command_error(error, sage_git::public_error::revert)
}

async fn continue_git_revert_inner(
    state: &AppState,
    request: GitRepositoryRevertContinueRequest,
    expected_transition_epoch: u64,
) -> AppResult<GitRepositoryRevertContinueResult> {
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
        sage_git::revert::continue_revert(&admitted.workspace).await,
        &LABELS,
    )?;
    Ok(GitRepositoryRevertContinueResult {
        project_id: request.project_id,
        root_id: request.root_id,
        transition_epoch: *admitted.transition_epoch,
        repositories: sage_git::index_status::index_project_status(admitted.repository_roots).await,
        error,
    })
}
