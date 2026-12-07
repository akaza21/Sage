use tauri::State;

use super::repository_mutation_common::{GitCommandLabels, run_git_root_command};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryBranchRenameRequest, GitRepositoryCheckoutResult,
};

const LABELS: GitCommandLabels<'static> =
    GitCommandLabels::same("Git rename branch", "rename branch");

#[tauri::command]
pub(crate) async fn rename_git_local_branch(
    state: State<'_, AppState>,
    request: GitRepositoryBranchRenameRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryCheckoutResult, GitFileMutationCommandError> {
    run_git_root_command(
        &state,
        request,
        expected_transition_epoch,
        &LABELS,
        sage_git::public_error::rename_branch,
        |ws, (from, to)| async move {
            sage_git::branch_rename::rename_listed_local_branch(&ws, &from, &to).await
        },
    )
    .await
}
