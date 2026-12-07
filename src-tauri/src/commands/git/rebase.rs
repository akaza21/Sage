use tauri::State;

use super::repository_mutation_common::{GitCommandLabels, command_error, run_on_admitted_root};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryRebaseContinueRequest,
    GitRepositoryRebaseContinueResult,
};

const LABELS: GitCommandLabels<'static> = GitCommandLabels {
    subject: "Continue rebase",
    requested: "rebase continue",
    outcome: "rebase",
};

#[tauri::command]
pub(crate) async fn continue_git_rebase(
    state: State<'_, AppState>,
    request: GitRepositoryRebaseContinueRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryRebaseContinueResult, GitFileMutationCommandError> {
    let GitRepositoryRebaseContinueRequest {
        project_id,
        root_id,
    } = request;
    run_on_admitted_root(
        &state,
        project_id,
        root_id,
        expected_transition_epoch,
        &LABELS,
        move |workspace| async move { sage_git::conflict::continue_rebase(&workspace).await },
    )
    .await
    .map_err(|error| command_error(error, sage_git::public_error::rebase))
}
