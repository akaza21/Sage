use tauri::State;

use super::repository_mutation_common::{GitCommandLabels, command_error, run_on_admitted_root};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryCheckoutRequest, GitRepositoryCheckoutResult,
};

const LABELS: GitCommandLabels<'static> = GitCommandLabels {
    subject: "Git create branch",
    requested: "Git create branch",
    outcome: "create branch",
};

#[tauri::command]
pub(crate) async fn create_git_local_branch(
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
            sage_git::branch_create::create_unlisted_local_branch(&workspace, &branch).await
        },
    )
    .await
    .map_err(|error| command_error(error, sage_git::public_error::create_branch))
}
