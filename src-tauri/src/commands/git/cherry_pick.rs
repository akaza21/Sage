use tauri::State;

use super::repository_mutation_common::{GitCommandLabels, command_error, run_on_admitted_root};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryCherryPickContinueRequest,
    GitRepositoryCherryPickContinueResult,
};

const LABELS: GitCommandLabels<'static> = GitCommandLabels {
    subject: "Continue cherry-pick",
    requested: "cherry-pick continue",
    outcome: "cherry-pick",
};

#[tauri::command]
pub(crate) async fn continue_git_cherry_pick(
    state: State<'_, AppState>,
    request: GitRepositoryCherryPickContinueRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryCherryPickContinueResult, GitFileMutationCommandError> {
    let GitRepositoryCherryPickContinueRequest {
        project_id,
        root_id,
    } = request;
    run_on_admitted_root(
        &state,
        project_id,
        root_id,
        expected_transition_epoch,
        &LABELS,
        move |workspace| async move { sage_git::conflict::continue_cherry_pick(&workspace).await },
    )
    .await
    .map_err(|error| command_error(error, sage_git::public_error::cherry_pick))
}
