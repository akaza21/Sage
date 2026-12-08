use std::collections::BTreeMap;

use tauri::{AppHandle, Manager, State};

use crate::state::AppState;
use sage_acp_core::{GoalChangedV1, GoalState, GoalStatus};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_service::pull_requests::{parse_github_pr_url, resolve_github_pr};
use sage_workbench_store::{
    ChatGoalRecord, ChatPullRequest, OverviewSectionPreferences, PullRequestState,
};

pub(crate) fn persist_goal_notice(app: &AppHandle, notice: &GoalChangedV1) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let owner = RuntimeOwner {
        project_id: notice.sage_project_id.clone(),
        chat_id: notice.sage_chat_id.clone(),
        session_id: notice.sage_agent_session_id.clone(),
        runtime_epoch: notice.runtime_epoch,
    };
    let Some(goal_state) = state.acp.goal_snapshot_for_owner(&owner) else {
        return;
    };
    let settings = state.settings.clone();
    let chat_id = notice.sage_chat_id.as_str().to_owned();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    tauri::async_runtime::spawn_blocking(move || match goal_state {
        GoalState::Goal { snapshot } => {
            use sha2::Digest;
            let digest = sha2::Sha256::digest(snapshot.objective.as_bytes());
            let goal_id: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
            let (status, completed_at_ms) = match snapshot.status {
                GoalStatus::Active => ("active", None),
                GoalStatus::Paused => ("paused", None),
                GoalStatus::Complete => ("completed", Some(now_ms)),
                GoalStatus::Blocked | GoalStatus::UsageLimited | GoalStatus::BudgetLimited => {
                    ("paused", None)
                }
            };
            let _ = settings.upsert_chat_goal(
                &chat_id,
                ChatGoalRecord {
                    id: format!("goal-{goal_id}"),
                    objective: snapshot.objective,
                    status: status.to_owned(),
                    iterations: snapshot
                        .progress
                        .as_ref()
                        .map_or(0, |p| u32::try_from(p.iterations).unwrap_or(u32::MAX)),
                    created_at_ms: now_ms,
                    completed_at_ms,
                    last_reason: snapshot.progress.and_then(|p| p.last_reason),
                },
            );
        }
        GoalState::NoGoal => {
            let _ = settings.complete_active_chat_goals(&chat_id, now_ms, None);
        }
        _ => {}
    });
}

const MAX_RESOLVE_URLS: usize = 64;
const MAX_LIVE_FETCH_PER_CALL: usize = 8;

#[tauri::command]
pub(crate) async fn get_overview_section_preferences(
    state: State<'_, AppState>,
) -> Result<OverviewSectionPreferences, String> {
    super::run_settings(state.settings.clone(), |settings| {
        settings.overview_section_preferences()
    })
    .await
}

#[tauri::command]
pub(crate) async fn set_overview_section_preferences(
    state: State<'_, AppState>,
    preferences: OverviewSectionPreferences,
) -> Result<OverviewSectionPreferences, String> {
    super::run_settings(state.settings.clone(), move |settings| {
        settings.set_overview_section_preferences(preferences)
    })
    .await
}

#[tauri::command]
pub(crate) async fn get_agent_overview_open(
    state: State<'_, AppState>,
    chat_id: String,
) -> Result<Option<bool>, String> {
    super::run_settings(state.settings.clone(), move |settings| {
        settings.agent_overview_open(&chat_id)
    })
    .await
}

#[tauri::command]
pub(crate) async fn set_agent_overview_open(
    state: State<'_, AppState>,
    chat_id: String,
    open: bool,
) -> Result<bool, String> {
    super::run_settings(state.settings.clone(), move |settings| {
        settings.set_agent_overview_open(&chat_id, open)
    })
    .await
}

#[tauri::command]
pub(crate) async fn list_chat_goals(
    state: State<'_, AppState>,
    chat_id: String,
) -> Result<Vec<ChatGoalRecord>, String> {
    super::run_settings(state.settings.clone(), move |settings| {
        settings.list_chat_goals(&chat_id)
    })
    .await
}

#[tauri::command]
pub(crate) async fn resolve_chat_pull_requests(
    state: State<'_, AppState>,
    chat_id: String,
    urls: Vec<String>,
) -> Result<Vec<ChatPullRequest>, String> {
    super::run_settings(state.settings.clone(), move |settings| {
        let existing = settings.list_chat_pull_requests(&chat_id)?;
        let mut by_key: BTreeMap<(String, u64), ChatPullRequest> = existing
            .into_iter()
            .map(|pr| ((pr.repo.clone(), pr.number), pr))
            .collect();
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);

        let mut fetched = 0usize;
        for raw_url in urls.into_iter().take(MAX_RESOLVE_URLS) {
            let Some(pr_ref) = parse_github_pr_url(&raw_url) else {
                continue;
            };
            let key = (pr_ref.repo.clone(), pr_ref.number);
            let stale = match by_key.get(&key) {
                None => true,
                Some(cached) => {
                    cached.state == PullRequestState::Unknown
                        || cached
                            .fetched_at_ms
                            .is_none_or(|ts| now_ms.saturating_sub(ts) >= 60_000)
                }
            };
            if stale && fetched < MAX_LIVE_FETCH_PER_CALL {
                fetched += 1;
                let resolved = resolve_github_pr(&pr_ref);
                settings.upsert_chat_pull_request(&chat_id, &resolved)?;
                by_key.insert(key, resolved);
            } else if let std::collections::btree_map::Entry::Vacant(slot) = by_key.entry(key) {
                let bare = ChatPullRequest {
                    number: pr_ref.number,
                    repo: pr_ref.repo.clone(),
                    url: pr_ref.url.clone(),
                    title: None,
                    state: PullRequestState::Unknown,
                    head_ref: None,
                    base_ref: None,
                    author: None,
                    body_preview: None,
                    fetched_at_ms: None,
                };
                settings.upsert_chat_pull_request(&chat_id, &bare)?;
                slot.insert(bare);
            }
        }
        settings.list_chat_pull_requests(&chat_id)
    })
    .await
}
