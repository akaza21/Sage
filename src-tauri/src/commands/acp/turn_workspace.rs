use crate::project_registry::ProjectRootAuthorityStore;
use tauri::State;

use crate::state::AppState;
use sage_acp_protocol::contract::{
    ClientIntentId, ProjectGeneration, SageAgentSessionId, SageChatId, SageProjectId,
};
use sage_acp_runtime::turn_workspace::{self, TurnWorkspaceChange};
use sage_acp_service::ipc::AcpIpcError;

use super::errors::{safe_message, store_error};
use super::helpers::{lock_acp_context, snapshot_for};

pub(super) fn forget_unprepared(
    state: &AppState,
    session: &SageAgentSessionId,
    intent: &ClientIntentId,
) {
    if turn_workspace::forget_unprepared(&state.database, session.as_str(), intent.as_str())
        .unwrap_or(false)
    {
        turn_workspace::cancel_background_capture(session.as_str(), intent.as_str());
    }
}

pub(super) fn cancel_for_turn(
    state: &AppState,
    session: &SageAgentSessionId,
    turn_id: &sage_acp_protocol::contract::SageTurnId,
) {
    let intent = sage_acp_store::store::queries::turn_client_intent_id(
        &state.database.connection(),
        session.as_str(),
        turn_id.as_str(),
    )
    .ok()
    .flatten();
    if let Some(intent) = intent {
        turn_workspace::cancel_background_capture(session.as_str(), &intent);
    }
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct TurnWorkspaceChangesRequest {
    project_id: SageProjectId,
    project_generation: ProjectGeneration,
    chat_id: SageChatId,
    turn_id: sage_acp_protocol::contract::SageTurnId,
}

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TurnWorkspaceChangesResponse {
    root_id: String,
    tracked: bool,
    truncated: bool,
    changes: Vec<TurnWorkspaceChange>,
}

pub(super) async fn mark_before_prompt(
    state: &AppState,
    transition: crate::state::ActiveProjectContext<'_>,
    client_intent_id: &ClientIntentId,
    session_id: &SageAgentSessionId,
) {
    mark_before_prompt_with(
        state,
        transition,
        client_intent_id,
        session_id,
        turn_workspace::try_capture_cached_baseline,
        |path| async move { turn_workspace::capture_uncached_baseline(&path).await },
    )
    .await;
}

async fn mark_before_prompt_with<F>(
    state: &AppState,
    transition: crate::state::ActiveProjectContext<'_>,
    client_intent_id: &ClientIntentId,
    session_id: &SageAgentSessionId,
    try_cached: impl FnOnce(&std::path::Path) -> Option<turn_workspace::BaselineCapture>,
    capture_uncached: impl FnOnce(std::path::PathBuf) -> F,
) where
    F: std::future::Future<Output = turn_workspace::BaselineCapture> + Send + 'static,
{
    let root = state.database.selected_project_root_authority(&transition);
    drop(transition);
    let Ok(root) = root else { return };
    let registered = turn_workspace::remember_pending(
        &state.database,
        session_id.as_str(),
        client_intent_id.as_str(),
        root.scope().2.as_str(),
        root.as_path(),
    )
    .ok();
    if registered != Some(true) {
        return;
    }
    if let Some(captured) = try_cached(root.as_path()) {
        turn_workspace::publish_captured_baseline(
            &state.database,
            session_id.as_str(),
            client_intent_id.as_str(),
            captured,
        );
    } else {
        turn_workspace::spawn_background_capture(
            &state.database,
            session_id.as_str(),
            client_intent_id.as_str(),
            capture_uncached(root.as_path().to_path_buf()),
        );
    }
}

pub(super) async fn relock_after_capture<'a>(
    state: &'a AppState,
    project_id: &SageProjectId,
    generation: ProjectGeneration,
    session_id: &SageAgentSessionId,
    client_intent_id: &ClientIntentId,
) -> Result<crate::state::ActiveProjectContext<'a>, AcpIpcError> {
    lock_acp_context(state, project_id, generation)
        .await
        .inspect_err(|_| forget_unprepared(state, session_id, client_intent_id))
}

#[tauri::command]
pub(crate) async fn get_acp_turn_workspace_changes(
    state: State<'_, AppState>,
    request: TurnWorkspaceChangesRequest,
) -> Result<TurnWorkspaceChangesResponse, AcpIpcError> {
    get_acp_turn_workspace_changes_inner(&state, request).await
}

pub(super) async fn get_acp_turn_workspace_changes_inner(
    state: &AppState,
    request: TurnWorkspaceChangesRequest,
) -> Result<TurnWorkspaceChangesResponse, AcpIpcError> {
    let (transition, _snapshot) = snapshot_for(
        state,
        request.project_id.clone(),
        request.project_generation,
        request.chat_id.clone(),
    )
    .await?;
    let root = state
        .database
        .selected_project_root_authority(&transition)
        .map_err(|_| AcpIpcError::Unavailable {
            reason: sage_acp_service::ipc::AcpUnavailableReason::CapabilityUnavailable,
            message: safe_message("The selected project root is unavailable."),
        })?;
    let changes = turn_workspace::turn_workspace_changes(
        &state.database,
        request.project_id.as_str(),
        request.chat_id.as_str(),
        request.turn_id.as_str(),
        root.scope().2.as_str(),
    )
    .map_err(store_error)?;
    Ok(TurnWorkspaceChangesResponse {
        root_id: root.scope().2.as_str().to_owned(),
        tracked: changes.tracked,
        truncated: changes.truncated,
        changes: changes.changes,
    })
}

#[cfg(test)]
mod tests;
