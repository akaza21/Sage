use std::future::Future;
#[cfg(test)]
use std::time::Duration;

use sage_core::error::{AppError, AppResult, GitContainmentState};
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryCheckoutRequest, GitRepositoryCheckoutResult,
    GitRepositoryCommitRequest, GitRepositoryCommitResult, GitRepositoryRemoteTransportRequest,
    GitRepositoryRemoteTransportResult,
};

use super::repository_mutation_common::{
    AdmittedRootRequest, GitCommandLabels, MAX_GIT_REMOTE_NAME_BYTES, check_root_identity,
    command_error, process_state, run_on_admitted_root,
};
use crate::state::AppState;

const CHECKOUT_LABELS: GitCommandLabels<'static> =
    GitCommandLabels::same("Git checkout", "checkout");

const COMMIT_LABELS: GitCommandLabels<'static> = GitCommandLabels::same("Git commit", "commit");

pub(crate) fn checkout_command_error(error: AppError) -> GitFileMutationCommandError {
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

pub(crate) async fn checkout_git_local_branch_inner(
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

pub(crate) async fn checkout_git_local_branch_with(
    state: &AppState,
    request: GitRepositoryCheckoutRequest,
    expected_transition_epoch: u64,
    before_checkout: impl Future<Output = ()>,
) -> AppResult<GitRepositoryCheckoutResult> {
    let (project_id, root_id, branch) = request.into_root_parts();
    run_on_admitted_root(
        state,
        project_id,
        root_id,
        expected_transition_epoch,
        &CHECKOUT_LABELS,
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

pub(crate) fn commit_command_error(error: AppError) -> GitFileMutationCommandError {
    command_error(error, sage_git::public_error::commit)
}

pub(crate) async fn commit_git_repository_inner(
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
pub(crate) async fn commit_git_repository_inner_with_timeout(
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

pub(crate) async fn commit_git_repository_inner_with_policy_override(
    state: &AppState,
    request: GitRepositoryCommitRequest,
    expected_transition_epoch: u64,
    process_policy: Option<sage_git::process::GitProcessPolicy>,
) -> AppResult<GitRepositoryCommitResult> {
    check_root_identity(&request.project_id, &request.root_id, &COMMIT_LABELS)?;
    let message = sage_git::commit::normalize_message(&request.message)?;
    run_on_admitted_root(
        state,
        request.project_id,
        request.root_id,
        expected_transition_epoch,
        &COMMIT_LABELS,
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

pub(crate) async fn transport_git_remote_inner(
    state: &AppState,
    request: GitRepositoryRemoteTransportRequest,
    expected_transition_epoch: u64,
    push: bool,
) -> Result<GitRepositoryRemoteTransportResult, GitFileMutationCommandError> {
    let name = if push { "Git push" } else { "Git fetch" };
    let labels = GitCommandLabels::same(name, "fetch or push");
    let GitRepositoryRemoteTransportRequest {
        project_id,
        root_id,
        remote,
    } = request;
    async {
        check_root_identity(&project_id, &root_id, &labels)?;
        if remote.is_empty() || remote.len() > MAX_GIT_REMOTE_NAME_BYTES {
            return Err(AppError::InvalidRequest(
                "Git fetch and push require an exact listed remote name".into(),
            ));
        }
        run_on_admitted_root(
            state,
            project_id,
            root_id,
            expected_transition_epoch,
            &labels,
            |workspace| async move {
                if push {
                    sage_git::remote_transport::push_listed_remote(&workspace, &remote).await
                } else {
                    sage_git::remote_transport::fetch_listed_remote(&workspace, &remote).await
                }
            },
        )
        .await
    }
    .await
    .map_err(|error| command_error(error, sage_git::public_error::remote_transport))
}
