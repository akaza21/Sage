use tauri::State;

use super::repository_mutation_common::{GitCommandLabels, command_error, run_on_admitted_root};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryRevertContinueRequest,
    GitRepositoryRevertContinueResult,
};

const LABELS: GitCommandLabels<'static> = GitCommandLabels {
    subject: "Continue revert",
    requested: "revert continue",
    outcome: "revert",
};

#[tauri::command]
pub(crate) async fn continue_git_revert(
    state: State<'_, AppState>,
    request: GitRepositoryRevertContinueRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryRevertContinueResult, GitFileMutationCommandError> {
    let GitRepositoryRevertContinueRequest {
        project_id,
        root_id,
    } = request;
    run_on_admitted_root(
        &state,
        project_id,
        root_id,
        expected_transition_epoch,
        &LABELS,
        move |workspace| async move { sage_git::revert::continue_revert(&workspace).await },
    )
    .await
    .map_err(|error| command_error(error, sage_git::public_error::revert))
}
