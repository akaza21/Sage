//! Tauri IPC commands for inspecting, opening, and cancelling delegated
//! cross-harness sub-threads from the Left Sidebar and Parent Overview UI.

use serde::{Deserialize, Serialize};
use tauri::{Emitter, State};

use crate::{
    acp::delegation::host::cancel_child_chat_inner, chat::lifecycle::validate_chat_identifier,
    state::AppState,
};
use sage_acp_service::delegation::{
    DELEGATED_SUBTHREADS_CHANGED_EVENT, DelegatedSubthreadSummary, DelegatedSubthreadsChangedV1,
    store::{ensure_subthread_tab_open, list_delegated_subthreads},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListDelegatedSubthreadsRequest {
    pub project_id: String,
    #[serde(default)]
    pub parent_chat_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OpenDelegatedSubthreadRequest {
    pub project_id: String,
    pub child_chat_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenDelegatedSubthreadResponse {
    pub child_chat_id: String,
    pub parent_chat_id: String,
    pub title: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelDelegatedSubthreadRequest {
    pub project_id: String,
    pub child_chat_id: String,
}

#[tauri::command]
pub async fn list_delegated_subthreads_command(
    state: State<'_, AppState>,
    request: ListDelegatedSubthreadsRequest,
) -> Result<Vec<DelegatedSubthreadSummary>, String> {
    validate_chat_identifier("Project ID", &request.project_id).map_err(|e| e.to_string())?;
    if let Some(parent) = &request.parent_chat_id {
        validate_chat_identifier("Parent Chat ID", parent).map_err(|e| e.to_string())?;
    }
    list_delegated_subthreads(
        &state.database.connection(),
        &request.project_id,
        request.parent_chat_id.as_deref(),
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn open_delegated_subthread_command(
    state: State<'_, AppState>,
    request: OpenDelegatedSubthreadRequest,
) -> Result<OpenDelegatedSubthreadResponse, String> {
    validate_chat_identifier("Project ID", &request.project_id).map_err(|e| e.to_string())?;
    validate_chat_identifier("Child Chat ID", &request.child_chat_id).map_err(|e| e.to_string())?;
    let mut conn = state
        .database
        .write_connection()
        .map_err(|e| e.to_string())?;
    let (parent_chat_id, title) =
        ensure_subthread_tab_open(&mut conn, &request.project_id, &request.child_chat_id)
            .map_err(|e| e.to_string())?;
    Ok(OpenDelegatedSubthreadResponse {
        child_chat_id: request.child_chat_id,
        parent_chat_id,
        title,
    })
}

#[tauri::command]
pub async fn cancel_delegated_subthread_command(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    request: CancelDelegatedSubthreadRequest,
) -> Result<(), String> {
    validate_chat_identifier("Project ID", &request.project_id).map_err(|e| e.to_string())?;
    validate_chat_identifier("Child Chat ID", &request.child_chat_id).map_err(|e| e.to_string())?;
    let parent_meta: Option<(String, String)> = state
        .database
        .connection()
        .query_row(
            "SELECT parent_chat_id, root_chat_id FROM delegated_subthreads
             WHERE project_id=?1 AND child_chat_id=?2",
            rusqlite::params![request.project_id, request.child_chat_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .ok();
    cancel_child_chat_inner(&state, &request.project_id, &request.child_chat_id);
    if let Some((parent_chat_id, root_chat_id)) = parent_meta {
        let _ = app.emit(
            DELEGATED_SUBTHREADS_CHANGED_EVENT,
            DelegatedSubthreadsChangedV1 {
                project_id: request.project_id,
                parent_chat_id,
                root_chat_id,
                child_chat_id: request.child_chat_id,
            },
        );
    }
    Ok(())
}
