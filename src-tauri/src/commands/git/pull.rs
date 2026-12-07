use tauri::State;

use super::repository_mutation_common::{GitCommandLabels, command_error, run_on_admitted_root};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryPullRequest, GitRepositoryPullResult,
};

const LABELS: GitCommandLabels<'static> = GitCommandLabels {
    subject: "Git pull",
    requested: "Git pull",
    outcome: "pull",
};

#[tauri::command]
pub(crate) async fn pull_git_repository(
    state: State<'_, AppState>,
    request: GitRepositoryPullRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryPullResult, GitFileMutationCommandError> {
    let GitRepositoryPullRequest {
        project_id,
        root_id,
    } = request;
    run_on_admitted_root(
        &state,
        project_id,
        root_id,
        expected_transition_epoch,
        &LABELS,
        move |workspace| async move { sage_git::pull::pull_fast_forward(&workspace).await },
    )
    .await
    .map_err(|error| command_error(error, sage_git::public_error::pull))
}
