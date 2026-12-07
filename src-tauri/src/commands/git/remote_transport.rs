use sage_core::error::AppError;
use tauri::State;

use super::repository_mutation_common::{
    GitCommandLabels, check_root_identity, command_error, run_on_admitted_root,
};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryRemoteTransportRequest,
    GitRepositoryRemoteTransportResult,
};

const MAX_GIT_REMOTE_NAME_BYTES: usize = 255;

#[tauri::command]
pub(crate) async fn fetch_git_remote(
    state: State<'_, AppState>,
    request: GitRepositoryRemoteTransportRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryRemoteTransportResult, GitFileMutationCommandError> {
    transport_git_remote_inner(&state, request, expected_transition_epoch, false).await
}

#[tauri::command]
pub(crate) async fn push_git_remote(
    state: State<'_, AppState>,
    request: GitRepositoryRemoteTransportRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryRemoteTransportResult, GitFileMutationCommandError> {
    transport_git_remote_inner(&state, request, expected_transition_epoch, true).await
}

async fn transport_git_remote_inner(
    state: &AppState,
    request: GitRepositoryRemoteTransportRequest,
    expected_transition_epoch: u64,
    push: bool,
) -> Result<GitRepositoryRemoteTransportResult, GitFileMutationCommandError> {
    let name = if push { "Git push" } else { "Git fetch" };
    let labels = GitCommandLabels {
        subject: name,
        requested: name,
        outcome: "fetch or push",
    };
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
