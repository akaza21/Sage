use sage_core::error::{AppError, AppResult};
use tauri::State;

use crate::repository_mutation_common::{
    GitCommandLabels, admit_root, check_root_identity, command_error, effect_unknown_error,
};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryCheckoutRequest, GitRepositoryCheckoutResult,
};

const LABELS: GitCommandLabels<'static> = GitCommandLabels {
    subject: "Git delete branch",
    requested: "Git delete branch",
    outcome: "delete branch",
};

#[tauri::command]
pub async fn delete_git_local_branch(
    state: State<'_, AppState>,
    request: GitRepositoryCheckoutRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryCheckoutResult, GitFileMutationCommandError> {
    delete_git_local_branch_inner(&state, request, expected_transition_epoch)
        .await
        .map_err(delete_branch_command_error)
}

fn delete_branch_command_error(error: AppError) -> GitFileMutationCommandError {
    command_error(error, sage_git::public_error::delete_branch)
}

async fn delete_git_local_branch_inner(
    state: &AppState,
    request: GitRepositoryCheckoutRequest,
    expected_transition_epoch: u64,
) -> AppResult<GitRepositoryCheckoutResult> {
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
        sage_git::branch_delete::delete_listed_local_branch(&admitted.workspace, &request.branch)
            .await,
        &LABELS,
    )?;
    Ok(GitRepositoryCheckoutResult {
        project_id: request.project_id,
        root_id: request.root_id,
        transition_epoch: *admitted.transition_epoch,
        repositories: sage_git::index_status::index_project_status(admitted.repository_roots).await,
        error,
    })
}
