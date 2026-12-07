#[cfg(test)]
use std::time::Duration;

use sage_core::error::{AppError, AppResult};
use tauri::State;

use super::repository_mutation_common::{GitCommandLabels, command_error, run_on_admitted_root};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryCommitRequest, GitRepositoryCommitResult,
};

const LABELS: GitCommandLabels<'static> = GitCommandLabels {
    subject: "Git commit",
    requested: "Git commit",
    outcome: "commit",
};

#[tauri::command]
pub(crate) async fn commit_git_repository(
    state: State<'_, AppState>,
    request: GitRepositoryCommitRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryCommitResult, GitFileMutationCommandError> {
    commit_git_repository_inner(&state, request, expected_transition_epoch)
        .await
        .map_err(commit_command_error)
}

fn commit_command_error(error: AppError) -> GitFileMutationCommandError {
    command_error(error, sage_git::public_error::commit)
}

async fn commit_git_repository_inner(
    state: &AppState,
    request: GitRepositoryCommitRequest,
    expected_transition_epoch: u64,
) -> AppResult<GitRepositoryCommitResult> {
    commit_git_repository_inner_with_policy_override(
        state,
        request,
        expected_transition_epoch,
        None,
    )
    .await
}

#[cfg(test)]
async fn commit_git_repository_inner_with_timeout(
    state: &AppState,
    request: GitRepositoryCommitRequest,
    expected_transition_epoch: u64,
    mutation_timeout: Duration,
) -> AppResult<GitRepositoryCommitResult> {
    commit_git_repository_inner_with_policy_override(
        state,
        request,
        expected_transition_epoch,
        Some(sage_git::process::GitProcessPolicy::post_spawn_failure(
            mutation_timeout,
        )),
    )
    .await
}

async fn commit_git_repository_inner_with_policy_override(
    state: &AppState,
    request: GitRepositoryCommitRequest,
    expected_transition_epoch: u64,
    process_policy: Option<sage_git::process::GitProcessPolicy>,
) -> AppResult<GitRepositoryCommitResult> {
    super::repository_mutation_common::check_root_identity(
        &request.project_id,
        &request.root_id,
        &LABELS,
    )?;
    let message = sage_git::commit::normalize_message(&request.message)?;
    run_on_admitted_root(
        state,
        request.project_id,
        request.root_id,
        expected_transition_epoch,
        &LABELS,
        |workspace| async move {
            match process_policy {
                Some(policy) => {
                    sage_git::commit::commit_staged_with_policy(&workspace, &message, policy).await
                }
                None => sage_git::commit::commit_staged(&workspace, &message).await,
            }
        },
    )
    .await
}

#[cfg(test)]
mod tests;
