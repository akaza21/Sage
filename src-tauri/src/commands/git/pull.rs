use sage_core::error::{AppError, AppResult};
use tauri::State;

use crate::repository_mutation_common::{
    GitCommandLabels, admit_root, check_root_identity, command_error, effect_unknown_error,
};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryPullRequest, GitRepositoryPullResult,
};

const LABELS: GitCommandLabels<'static> = GitCommandLabels {
    subject: "Git pull",
    requested: "Git pull",
    outcome: "pull",
};

#[tauri::command]
pub async fn pull_git_repository(
    state: State<'_, AppState>,
    request: GitRepositoryPullRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryPullResult, GitFileMutationCommandError> {
    pull_git_repository_inner(&state, request, expected_transition_epoch)
        .await
        .map_err(pull_command_error)
}

fn pull_command_error(error: AppError) -> GitFileMutationCommandError {
    command_error(error, sage_git::public_error::pull)
}

async fn pull_git_repository_inner(
    state: &AppState,
    request: GitRepositoryPullRequest,
    expected_transition_epoch: u64,
) -> AppResult<GitRepositoryPullResult> {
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
        sage_git::pull::pull_fast_forward(&admitted.workspace).await,
        &LABELS,
    )?;
    Ok(GitRepositoryPullResult {
        project_id: request.project_id,
        root_id: request.root_id,
        transition_epoch: *admitted.transition_epoch,
        repositories: sage_git::index_status::index_project_status(admitted.repository_roots).await,
        error,
    })
}
