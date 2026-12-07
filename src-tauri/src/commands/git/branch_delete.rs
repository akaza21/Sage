use tauri::State;

use super::repository_mutation_common::{GitCommandLabels, command_error, run_on_admitted_root};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryCheckoutRequest, GitRepositoryCheckoutResult,
};

const LABELS: GitCommandLabels<'static> = GitCommandLabels {
    subject: "Git delete branch",
    requested: "Git delete branch",
    outcome: "delete branch",
};

#[tauri::command]
pub(crate) async fn delete_git_local_branch(
    state: State<'_, AppState>,
    request: GitRepositoryCheckoutRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryCheckoutResult, GitFileMutationCommandError> {
    let GitRepositoryCheckoutRequest {
        project_id,
        root_id,
        branch,
    } = request;
    run_on_admitted_root(
        &state,
        project_id,
        root_id,
        expected_transition_epoch,
        &LABELS,
        move |workspace| async move {
            sage_git::branch_delete::delete_listed_local_branch(&workspace, &branch).await
        },
    )
    .await
    .map_err(|error| command_error(error, sage_git::public_error::delete_branch))
}
