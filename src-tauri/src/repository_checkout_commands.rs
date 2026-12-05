use sage_core::error::{AppError, AppResult, GitContainmentState};
use tauri::State;

use crate::repository_mutation_common::{
    GitCommandLabels, admit_root, check_root_identity, effect_unknown_error, process_state,
};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryCheckoutRequest, GitRepositoryCheckoutResult,
};

const LABELS: GitCommandLabels<'static> = GitCommandLabels {
    subject: "Git checkout",
    requested: "Git checkout",
    outcome: "checkout",
};

#[tauri::command]
pub async fn checkout_git_local_branch(
    state: State<'_, AppState>,
    request: GitRepositoryCheckoutRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryCheckoutResult, GitFileMutationCommandError> {
    checkout_git_local_branch_inner(&state, request, expected_transition_epoch)
        .await
        .map_err(checkout_command_error)
}

fn checkout_command_error(error: AppError) -> GitFileMutationCommandError {
    match error {
        AppError::GitContainment { state, .. } => GitFileMutationCommandError::Containment {
            process_state: process_state(state),
            // The repository lease outlives a Git process that may still run.
            message: match state {
                GitContainmentState::TerminatedUnreaped => {
                    sage_git::public_error::containment().into()
                }
                GitContainmentState::PotentiallyRunning => format!(
                    "A prior Git process may still be changing files in this repository. Restart Sage before retrying. {}",
                    crate::repository_mutation_guard::LEASE_KEPT
                ),
            },
        },
        error => GitFileMutationCommandError::Failed {
            message: sage_git::public_error::checkout(&error),
        },
    }
}

async fn checkout_git_local_branch_inner(
    state: &AppState,
    request: GitRepositoryCheckoutRequest,
    expected_transition_epoch: u64,
) -> AppResult<GitRepositoryCheckoutResult> {
    checkout_git_local_branch_with(
        state,
        request,
        expected_transition_epoch,
        std::future::ready(()),
    )
    .await
}

async fn checkout_git_local_branch_with(
    state: &AppState,
    request: GitRepositoryCheckoutRequest,
    expected_transition_epoch: u64,
    before_checkout: impl std::future::Future<Output = ()>,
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
    let workspace = &admitted.workspace;
    // No agent turn runs or starts in this repository during the switch; the
    // status refresh below runs after the lease is released.
    let checkout_result = crate::repository_mutation_guard::with_idle_repository(
        &state.database,
        workspace,
        crate::repository_mutation_guard::RepositoryOperation::SWITCH_BRANCHES,
        || async {
            before_checkout.await;
            sage_git::checkout::checkout_listed_local_branch(workspace, &request.branch).await
        },
    )
    .await;
    let error = effect_unknown_error(checkout_result, &LABELS)?;
    Ok(GitRepositoryCheckoutResult {
        project_id: request.project_id,
        root_id: request.root_id,
        transition_epoch: *admitted.transition_epoch,
        repositories: sage_git::index_status::index_project_status(admitted.repository_roots).await,
        error,
    })
}

#[cfg(test)]
mod tests;
