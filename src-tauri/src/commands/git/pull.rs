use tauri::State;

use super::repository_mutation_common::{GitCommandLabels, run_git_root_command};
use crate::state::AppState;
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitRepositoryPullRequest, GitRepositoryPullResult,
};

const LABELS: GitCommandLabels<'static> = GitCommandLabels::same("Git pull", "pull");

#[tauri::command]
pub(crate) async fn pull_git_repository(
    state: State<'_, AppState>,
    request: GitRepositoryPullRequest,
    expected_transition_epoch: u64,
) -> Result<GitRepositoryPullResult, GitFileMutationCommandError> {
    run_git_root_command(
        &state,
        request,
        expected_transition_epoch,
        &LABELS,
        sage_git::public_error::pull,
        |ws, ()| async move { sage_git::pull::pull_fast_forward(&ws).await },
    )
    .await
}
