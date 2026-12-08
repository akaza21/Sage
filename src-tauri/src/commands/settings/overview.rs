use std::{
    collections::{BTreeMap, HashSet},
    sync::{Mutex, OnceLock},
};

use tauri::{AppHandle, Manager, State};

use crate::state::AppState;
use sage_acp_core::{GoalChangedV1, GoalState, GoalStatus};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_service::pull_requests::{parse_github_pr_url, resolve_github_pr};
use sage_workbench_store::{
    ChatGoalRecord, ChatPullRequest, OverviewSectionPreferences, PullRequestState,
};

static GOAL_WRITE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static IN_FLIGHT_PRS: OnceLock<Mutex<HashSet<(String, u64)>>> = OnceLock::new();

struct InFlightPrGuard {
    key: (String, u64),
}

impl Drop for InFlightPrGuard {
    fn drop(&mut self) {
        if let Some(set) = IN_FLIGHT_PRS.get()
            && let Ok(mut guard) = set.lock()
        {
            guard.remove(&self.key);
        }
    }
}

fn claim_in_flight_pr(key: (String, u64)) -> Option<InFlightPrGuard> {
    let set = IN_FLIGHT_PRS.get_or_init(|| Mutex::new(HashSet::new()));
    let mut guard = set
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.insert(key.clone()).then_some(InFlightPrGuard { key })
}

pub(crate) fn persist_goal_notice(app: &AppHandle, notice: &GoalChangedV1) {
    let app = app.clone();
    let owner = RuntimeOwner {
        project_id: notice.sage_project_id.clone(),
        chat_id: notice.sage_chat_id.clone(),
        session_id: notice.sage_agent_session_id.clone(),
        runtime_epoch: notice.runtime_epoch,
    };
    let chat_id = notice.sage_chat_id.as_str().to_owned();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    tauri::async_runtime::spawn_blocking(move || {
        let _serial = GOAL_WRITE_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };
        let Some(goal_state) = state.acp.goal_snapshot_for_owner(&owner) else {
            return;
        };
        let settings = &state.settings;
        match goal_state {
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
                let _ = settings.cancel_active_chat_goals(&chat_id, now_ms, None);
            }
            _ => {}
        }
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
    let settings = state.settings.clone();
    let existing = super::run_settings(settings.clone(), {
        let chat_id = chat_id.clone();
        move |s| s.list_chat_pull_requests(&chat_id)
    })
    .await?;
    let by_key: BTreeMap<(String, u64), ChatPullRequest> = existing
        .into_iter()
        .map(|pr| ((pr.repo.clone(), pr.number), pr))
        .collect();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);

    let mut to_fetch = Vec::new();
    let mut to_seed_bare = Vec::new();
    let mut seen_keys = HashSet::new();
    for raw_url in urls.into_iter().take(MAX_RESOLVE_URLS) {
        let Some(pr_ref) = parse_github_pr_url(&raw_url) else {
            continue;
        };
        let key = (pr_ref.repo.clone(), pr_ref.number);
        if !seen_keys.insert(key.clone()) {
            continue;
        }
        let stale = match by_key.get(&key) {
            None => true,
            Some(cached) => {
                cached.state == PullRequestState::Unknown
                    || cached
                        .fetched_at_ms
                        .is_none_or(|ts| now_ms.saturating_sub(ts) >= 60_000)
            }
        };
        if stale && to_fetch.len() < MAX_LIVE_FETCH_PER_CALL {
            to_fetch.push(pr_ref);
        } else if !by_key.contains_key(&key) {
            to_seed_bare.push(ChatPullRequest {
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
            });
        }
    }

    let fetched: Vec<ChatPullRequest> = if to_fetch.is_empty() {
        Vec::new()
    } else {
        tauri::async_runtime::spawn_blocking(move || {
            let mut results = Vec::with_capacity(to_fetch.len());
            for pr_ref in to_fetch {
                let key = (pr_ref.repo.clone(), pr_ref.number);
                let Some(_guard) = claim_in_flight_pr(key) else {
                    continue;
                };
                results.push(resolve_github_pr(&pr_ref));
            }
            results
        })
        .await
        .map_err(|_| "pull request resolution task failed".to_owned())?
    };

    super::run_settings(settings, move |s| {
        for pr in fetched.into_iter().chain(to_seed_bare) {
            s.upsert_chat_pull_request(&chat_id, &pr)?;
        }
        s.list_chat_pull_requests(&chat_id)
    })
    .await
}
