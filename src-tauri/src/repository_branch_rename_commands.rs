use sage_core::error::{AppError, AppResult};
use tauri::State;

use crate::repository_mutation_common::{
    GitCommandLabels, admit_root, check_root_identity, command_error, effect_unknown_error,
};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryBranchRenameRequest, GitRepositoryCheckoutResult,
};

const LABELS: GitCommandLabels<'static> = GitCommandLabels {
    subject: "Git rename branch",
    requested: "Git rename branch",
    outcome: "rename branch",
};

#[tauri::command]
pub async fn rename_git_local_branch(
    state: State<'_, AppState>,
    request: GitRepositoryBranchRenameRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryCheckoutResult, GitFileMutationCommandError> {
    rename_git_local_branch_inner(&state, request, expected_transition_epoch)
        .await
        .map_err(rename_branch_command_error)
}

fn rename_branch_command_error(error: AppError) -> GitFileMutationCommandError {
    command_error(error, sage_git::public_error::rename_branch)
}

async fn rename_git_local_branch_inner(
    state: &AppState,
    request: GitRepositoryBranchRenameRequest,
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
        sage_git::branch_rename::rename_listed_local_branch(
            &admitted.workspace,
            &request.from,
            &request.to,
        )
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
