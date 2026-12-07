use rusqlite::OptionalExtension;
use tauri::State;

use crate::project_registry::ProjectRegistryStore;
use crate::state::AppState;
use sage_acp_protocol::contract::{
    ClientIntentId, ProjectGeneration, SageAgentSessionId, SageChatId, SageProjectId,
};
use sage_acp_runtime::turn_workspace::{
    self, TurnUntrackedEditScope, TurnWorkspaceChange, turn_untracked_edit_scope,
};
use sage_acp_service::ipc::AcpIpcError;

use super::errors::{safe_message, store_error};
use super::helpers::{lock_acp_context, snapshot_for};

pub(super) fn forget_unprepared(
    state: &AppState,
    session: &SageAgentSessionId,
    intent: &ClientIntentId,
) {
    if turn_workspace::forget_unprepared(
        &state.database.connection(),
        session.as_str(),
        intent.as_str(),
    )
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
    let intent: Option<String> = state
        .database
        .connection()
        .query_row(
            "SELECT client_intent_id FROM turns WHERE session_id=?1 AND id=?2",
            rusqlite::params![session.as_str(), turn_id.as_str()],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten();
    if let Some(intent) = intent {
        turn_workspace::cancel_background_capture(session.as_str(), &intent);
    }
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TurnWorkspaceChangesRequest {
    project_id: SageProjectId,
    project_generation: ProjectGeneration,
    chat_id: SageChatId,
    turn_id: sage_acp_protocol::contract::SageTurnId,
}

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnWorkspaceChangesResponse {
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
    let registered = state
        .database
        .write_connection()
        .ok()
        .and_then(|mut connection| {
            turn_workspace::remember_pending(
                &mut connection,
                session_id.as_str(),
                client_intent_id.as_str(),
                root.scope().2.as_str(),
                root.as_path(),
            )
            .ok()
        });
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
pub async fn get_acp_turn_workspace_changes(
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
    let connection = state.database.connection();
    let turn: Option<(String, String)> = connection
        .query_row(
            concat!(
                "SELECT t.client_intent_id,t.session_id FROM turns t
                 WHERE t.project_id=?1 AND t.chat_id=?2 AND t.id=?3 AND t.terminal_at IS NOT NULL AND ",
                sage_acp_store::store::turn_undo::visible_turn!("t.session_id", "t.id")
            ),
            rusqlite::params![
                request.project_id.as_str(),
                request.chat_id.as_str(),
                request.turn_id.as_str()
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| store_error(sage_acp_store::store::StoreError::Database(error)))?;
    let changes = match turn {
        Some((key, session)) => match turn_untracked_edit_scope(
            &connection,
            request.project_id.as_str(),
            request.chat_id.as_str(),
            &session,
            request.turn_id.as_str(),
        )
        .map_err(store_error)?
        {
            TurnUntrackedEditScope::None => turn_workspace::TurnWorkspaceChanges {
                tracked: true,
                truncated: false,
                changes: Vec::new(),
            },
            TurnUntrackedEditScope::EditPaths(paths) => {
                let loaded =
                    turn_workspace::load(&connection, &session, &key, root.scope().2.as_str())
                        .map_err(store_error)?;
                turn_workspace::filter_touched_paths(loaded, &paths)
            }
            TurnUntrackedEditScope::WorkspaceDiff => {
                turn_workspace::load(&connection, &session, &key, root.scope().2.as_str())
                    .map_err(store_error)?
            }
        },
        _ => turn_workspace::TurnWorkspaceChanges::untracked(),
    };
    Ok(TurnWorkspaceChangesResponse {
        root_id: root.scope().2.as_str().to_owned(),
        tracked: changes.tracked,
        truncated: changes.truncated,
        changes: changes.changes,
    })
}

#[cfg(test)]
pub(super) fn turn_may_have_untracked_workspace_edits(
    connection: &rusqlite::Connection,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    turn_id: &str,
) -> Result<bool, sage_acp_store::store::StoreError> {
    Ok(
        turn_untracked_edit_scope(connection, project_id, chat_id, session_id, turn_id)?
            != TurnUntrackedEditScope::None,
    )
}

#[cfg(test)]
mod tests;
