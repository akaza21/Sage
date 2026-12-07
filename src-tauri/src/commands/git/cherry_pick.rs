use tauri::State;

use super::repository_mutation_common::{GitCommandLabels, run_git_root_command};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryCherryPickContinueRequest,
    GitRepositoryCherryPickContinueResult,
};

const LABELS: GitCommandLabels<'static> = GitCommandLabels::new(
    "Continue cherry-pick",
    "cherry-pick continue",
    "cherry-pick",
);

#[tauri::command]
pub(crate) async fn continue_git_cherry_pick(
    state: State<'_, AppState>,
    request: GitRepositoryCherryPickContinueRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryCherryPickContinueResult, GitFileMutationCommandError> {
    run_git_root_command(
        &state,
        request,
        expected_transition_epoch,
        &LABELS,
        sage_git::public_error::cherry_pick,
        |ws, ()| async move { sage_git::conflict::continue_cherry_pick(&ws).await },
    )
    .await
}
