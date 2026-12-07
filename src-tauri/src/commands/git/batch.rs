use super::mutation::git_mutation_command_error;
use super::repository_mutation_common::{
    GitCommandLabels, MAX_GIT_PROJECT_ID_BYTES, admit_root, refreshed_effect_unknown_error,
};
use crate::state::AppState;
use sage_core::error::{AppError, AppResult};
use sage_domain::{
    file_operations::{
        GitFileMutationAction, GitFileMutationCommandError, GitFileMutationResult,
        GitPathsMutationRequest,
    },
    repository::ProjectRepositoryStatus,
};
use sage_workspace::Workspace;
use tauri::State;

const LABELS: GitCommandLabels<'static> = GitCommandLabels {
    subject: "Git batch",
    requested: "Git batch",
    outcome: "batch",
};

#[tauri::command]
pub(crate) async fn stage_git_paths(
    state: State<'_, AppState>,
    request: GitPathsMutationRequest,
    expected_transition_epoch: u64,
) -> Result<GitFileMutationResult, GitFileMutationCommandError> {
    mutate_git_paths_inner(
        &state,
        request,
        GitFileMutationAction::Stage,
        expected_transition_epoch,
    )
    .await
    .map_err(git_mutation_command_error)
}

#[tauri::command]
pub(crate) async fn unstage_git_paths(
    state: State<'_, AppState>,
    request: GitPathsMutationRequest,
    expected_transition_epoch: u64,
) -> Result<GitFileMutationResult, GitFileMutationCommandError> {
    mutate_git_paths_inner(
        &state,
        request,
        GitFileMutationAction::Unstage,
        expected_transition_epoch,
    )
    .await
    .map_err(git_mutation_command_error)
}

#[tauri::command]
pub(crate) async fn discard_git_paths(
    state: State<'_, AppState>,
    request: GitPathsMutationRequest,
    expected_transition_epoch: u64,
) -> Result<GitFileMutationResult, GitFileMutationCommandError> {
    mutate_git_paths_inner(
        &state,
        request,
        GitFileMutationAction::Discard,
        expected_transition_epoch,
    )
    .await
    .map_err(git_mutation_command_error)
}

async fn mutate_git_paths_inner(
    state: &AppState,
    request: GitPathsMutationRequest,
    action: GitFileMutationAction,
    expected_transition_epoch: u64,
) -> AppResult<GitFileMutationResult> {
    if request.project_id.is_empty()
        || request.project_id.len() > MAX_GIT_PROJECT_ID_BYTES
        || request.resources.is_empty()
        || request.resources.len() > sage_git::batch::MAX_BATCH_PATHS
    {
        return Err(AppError::InvalidRequest(
            "Git batch identity or path count exceeds its bounded contract".into(),
        ));
    }
    if action == GitFileMutationAction::Discard && !request.discard_confirmed {
        return Err(AppError::InvalidRequest(
            "Git discard requires explicit confirmation".into(),
        ));
    }
    let root_id = &request.resources[0].root_id;
    if request
        .resources
        .iter()
        .any(|resource| resource.root_id != *root_id)
    {
        return Err(AppError::InvalidRequest(
            "Git batch paths must belong to one Project root".into(),
        ));
    }
    let admitted = admit_root(
        state,
        &request.project_id,
        root_id,
        expected_transition_epoch,
        &LABELS,
    )
    .await?;
    let error = refreshed_effect_unknown_error(
        sage_git::batch::mutate_paths(&admitted.workspace, &request.resources, action).await,
    )?;
    Ok(GitFileMutationResult {
        project_id: request.project_id,
        transition_epoch: *admitted.transition_epoch,
        repositories: project_status(admitted.repository_roots).await,
        error,
    })
}

pub(super) async fn project_status(
    roots: Vec<(String, AppResult<Workspace>)>,
) -> ProjectRepositoryStatus {
    sage_git::project_status(
        roots
            .into_iter()
            .map(|(root_id, workspace)| (root_id, workspace.map_err(|error| error.to_string())))
            .collect(),
    )
    .await
}

#[cfg(test)]
mod tests;
