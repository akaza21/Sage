use tauri::State;

use super::repository_mutation_common::{GitCommandLabels, command_error, run_on_admitted_root};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryBranchRenameRequest, GitRepositoryCheckoutResult,
};

const LABELS: GitCommandLabels<'static> = GitCommandLabels {
    subject: "Git rename branch",
    requested: "Git rename branch",
    outcome: "rename branch",
};

#[tauri::command]
pub(crate) async fn rename_git_local_branch(
    state: State<'_, AppState>,
    request: GitRepositoryBranchRenameRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryCheckoutResult, GitFileMutationCommandError> {
    let GitRepositoryBranchRenameRequest {
        project_id,
        root_id,
        from,
        to,
    } = request;
    run_on_admitted_root(
        &state,
        project_id,
        root_id,
        expected_transition_epoch,
        &LABELS,
        move |workspace| async move {
            sage_git::branch_rename::rename_listed_local_branch(&workspace, &from, &to).await
        },
    )
    .await
    .map_err(|error| command_error(error, sage_git::public_error::rename_branch))
}
