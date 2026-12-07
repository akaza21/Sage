use tauri::State;

use super::repository_mutation_common::{GitCommandLabels, run_git_root_command};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryCheckoutRequest, GitRepositoryCheckoutResult,
};

const LABELS: GitCommandLabels<'static> =
    GitCommandLabels::same("Git create branch", "create branch");

#[tauri::command]
pub(crate) async fn create_git_local_branch(
    state: State<'_, AppState>,
    request: GitRepositoryCheckoutRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryCheckoutResult, GitFileMutationCommandError> {
    run_git_root_command(
        &state,
        request,
        expected_transition_epoch,
        &LABELS,
        sage_git::public_error::create_branch,
        |ws, branch| async move {
            sage_git::branch_create::create_unlisted_local_branch(&ws, &branch).await
        },
    )
    .await
}
