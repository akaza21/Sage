use sage_core::error::{AppError, AppResult};
use tauri::State;

use crate::repository_mutation_common::{
    GitCommandLabels, admit_root, check_root_identity, command_error, effect_unknown_error,
};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryRebaseContinueRequest,
    GitRepositoryRebaseContinueResult,
};

const LABELS: GitCommandLabels<'static> = GitCommandLabels {
    subject: "Continue rebase",
    requested: "rebase continue",
    outcome: "rebase",
};

#[tauri::command]
pub async fn continue_git_rebase(
    state: State<'_, AppState>,
    request: GitRepositoryRebaseContinueRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryRebaseContinueResult, GitFileMutationCommandError> {
    continue_git_rebase_inner(&state, request, expected_transition_epoch)
        .await
        .map_err(rebase_command_error)
}

fn rebase_command_error(error: AppError) -> GitFileMutationCommandError {
    command_error(error, sage_git::public_error::rebase)
}

async fn continue_git_rebase_inner(
    state: &AppState,
    request: GitRepositoryRebaseContinueRequest,
    expected_transition_epoch: u64,
) -> AppResult<GitRepositoryRebaseContinueResult> {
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
        sage_git::conflict::continue_rebase(&admitted.workspace).await,
        &LABELS,
    )?;
    Ok(GitRepositoryRebaseContinueResult {
        project_id: request.project_id,
        root_id: request.root_id,
        transition_epoch: *admitted.transition_epoch,
        repositories: sage_git::index_status::index_project_status(admitted.repository_roots).await,
        error,
    })
}
