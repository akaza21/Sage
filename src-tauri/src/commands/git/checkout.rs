use sage_core::error::{AppError, AppResult, GitContainmentState};
use tauri::State;

use super::repository_mutation_common::{GitCommandLabels, process_state, run_on_admitted_root};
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
pub(crate) async fn checkout_git_local_branch(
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
            message: match state {
                GitContainmentState::TerminatedUnreaped => {
                    sage_git::public_error::containment().into()
                }
                GitContainmentState::PotentiallyRunning => format!(
                    "A prior Git process may still be changing files in this repository. Restart Sage before retrying. {}",
                    sage_acp_runtime::repository_mutation_guard::LEASE_KEPT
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
    let GitRepositoryCheckoutRequest {
        project_id,
        root_id,
        branch,
    } = request;
    run_on_admitted_root(
        state,
        project_id,
        root_id,
        expected_transition_epoch,
        &LABELS,
        |workspace| async move {
            sage_acp_runtime::repository_mutation_guard::with_idle_repository(
                &state.database,
                &workspace,
                sage_acp_runtime::repository_mutation_guard::RepositoryOperation::SWITCH_BRANCHES,
                || async {
                    before_checkout.await;
                    sage_git::checkout::checkout_listed_local_branch(&workspace, &branch).await
                },
            )
            .await
        },
    )
    .await
}

#[cfg(test)]
mod tests;
