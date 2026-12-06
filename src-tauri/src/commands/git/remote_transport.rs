use sage_core::error::{AppError, AppResult};
use tauri::State;

use crate::repository_mutation_common::{
    GitCommandLabels, admit_root, check_root_identity, command_error, effect_unknown_error,
};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryRemoteTransportRequest,
    GitRepositoryRemoteTransportResult,
};

const MAX_GIT_REMOTE_NAME_BYTES: usize = 255;

#[tauri::command]
pub async fn fetch_git_remote(
    state: State<'_, AppState>,
    request: GitRepositoryRemoteTransportRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryRemoteTransportResult, GitFileMutationCommandError> {
    transport_git_remote_inner(
        &state,
        request,
        expected_transition_epoch,
        RemoteTransport::Fetch,
    )
    .await
    .map_err(remote_transport_command_error)
}

#[tauri::command]
pub async fn push_git_remote(
    state: State<'_, AppState>,
    request: GitRepositoryRemoteTransportRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryRemoteTransportResult, GitFileMutationCommandError> {
    transport_git_remote_inner(
        &state,
        request,
        expected_transition_epoch,
        RemoteTransport::Push,
    )
    .await
    .map_err(remote_transport_command_error)
}

enum RemoteTransport {
    Fetch,
    Push,
}

impl RemoteTransport {
    fn labels(&self) -> GitCommandLabels<'static> {
        let (subject, requested) = match self {
            Self::Fetch => ("Git fetch", "Git fetch"),
            Self::Push => ("Git push", "Git push"),
        };
        GitCommandLabels {
            subject,
            requested,
            outcome: "fetch or push",
        }
    }
}

fn remote_transport_command_error(error: AppError) -> GitFileMutationCommandError {
    command_error(error, sage_git::public_error::remote_transport)
}

async fn transport_git_remote_inner(
    state: &AppState,
    request: GitRepositoryRemoteTransportRequest,
    expected_transition_epoch: u64,
    transport: RemoteTransport,
) -> AppResult<GitRepositoryRemoteTransportResult> {
    let labels = transport.labels();
    check_root_identity(&request.project_id, &request.root_id, &labels)?;
    if request.remote.is_empty() || request.remote.len() > MAX_GIT_REMOTE_NAME_BYTES {
        return Err(AppError::InvalidRequest(
            "Git fetch and push require an exact listed remote name".into(),
        ));
    }
    let admitted = admit_root(
        state,
        &request.project_id,
        &request.root_id,
        expected_transition_epoch,
        &labels,
    )
    .await?;
    let workspace = &admitted.workspace;
    let transport_result = match transport {
        RemoteTransport::Fetch => {
            sage_git::remote_transport::fetch_listed_remote(workspace, &request.remote).await
        }
        RemoteTransport::Push => {
            sage_git::remote_transport::push_listed_remote(workspace, &request.remote).await
        }
    };
    let error = effect_unknown_error(transport_result, &labels)?;
    Ok(GitRepositoryRemoteTransportResult {
        project_id: request.project_id,
        root_id: request.root_id,
        transition_epoch: *admitted.transition_epoch,
        repositories: sage_git::index_status::index_project_status(admitted.repository_roots).await,
        error,
    })
}
