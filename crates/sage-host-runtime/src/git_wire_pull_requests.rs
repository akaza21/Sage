use sage_host_protocol::rpc::PullRequestAction;
use sage_repo_state::PullRequestsSnapshot;

use crate::local_engine::LocalHostEngine;

pub(crate) fn watch_pull_requests(
    engine: &LocalHostEngine,
    actions: Vec<PullRequestAction>,
) -> PullRequestsSnapshot {
    let repo_state = engine.repo_state();
    for action in actions {
        match action {
            PullRequestAction::ShowBranch { project_id } => {
                repo_state.subscribe_branch_pull_requests(project_id.as_deref());
            }
            PullRequestAction::WindowFocus { is_focused: true } => repo_state.window_focused(None),
            PullRequestAction::WindowFocus { is_focused: false } => {
                repo_state.set_window_focused(false);
            }
            PullRequestAction::LinkToChat { chat_id, urls } => {
                repo_state.link_chat_pull_requests(&chat_id, &urls);
            }
            PullRequestAction::AskForChat { chat_id } => {
                repo_state.refresh_chat_pull_requests(&chat_id);
            }
            PullRequestAction::AskForBranch => repo_state.refresh_branch_pull_requests(),
        }
    }
    repo_state.pull_requests_snapshot()
}
