use tauri::{Manager, State};

use crate::{
    chat::fork::{committed_transition, stale},
    state::AppState,
};
use sage_acp_protocol::{
    contract::{SageChatId, SageProjectId},
    intent::ExternalId,
};
use sage_acp_service::service::{ImportLister, ImportedHistory, ListedSessions};
use sage_acp_store::store::native_import::imported_session;
use sage_domain::{chat::ProjectLayoutRequest, project::ProjectTransitionResult};
use sage_workbench_store::native_session_import::ImportChatStore;

const MAX_CURSOR_BYTES: usize = 1024;
const IMPORT_UNFINISHED: &str = "The session did not open; try again";
const STALE_IMPORT: &str = "opening the session";

#[tauri::command]
pub(crate) async fn list_native_sessions(
    app: tauri::AppHandle,
    project_id: String,
    cursor: Option<String>,
    lister: Option<ImportLister>,
) -> Result<ListedSessions, String> {
    let project = SageProjectId::parse(project_id).map_err(|error| error.to_string())?;
    if cursor
        .as_ref()
        .is_some_and(|cursor| cursor.len() > MAX_CURSOR_BYTES)
    {
        return Err("The session list cursor is invalid".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<AppState>()
            .acp
            .list_importable_sessions(&project, cursor, lister.as_ref())
    })
    .await
    .map_err(|_| IMPORT_UNFINISHED.to_owned())?
    .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) async fn import_native_session(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    current_layout: ProjectLayoutRequest,
    lister: ImportLister,
    thread_id: String,
    title: String,
    expected_transition_epoch: u64,
) -> Result<ProjectTransitionResult, String> {
    let project = SageProjectId::parse(current_layout.project_id.clone())
        .map_err(|error| error.to_string())?;
    let thread =
        ExternalId::new("externalSessionId", thread_id).map_err(|error| error.to_string())?;
    stale(
        *state.project_transitions.lock().await,
        expected_transition_epoch,
        STALE_IMPORT,
    )?;
    let handle = app.clone();
    let native = thread.clone();
    let (lister, history) = tauri::async_runtime::spawn_blocking(move || {
        handle
            .state::<AppState>()
            .acp
            .read_import_history(&project, &lister, native.as_str())
    })
    .await
    .map_err(|_| IMPORT_UNFINISHED.to_owned())?
    .map_err(|error| error.to_string())?;
    let mut epoch = state.project_transitions.lock().await;
    stale(*epoch, expected_transition_epoch, STALE_IMPORT)?;
    let database = state.database.clone();
    let layout = current_layout.clone();
    tauri::async_runtime::spawn_blocking(move || {
        database.create_import_chat(&layout, &lister, &thread, &title, &history)
    })
    .await
    .map_err(|_| IMPORT_UNFINISHED.to_owned())?
    .map_err(|error| error.to_string())?;
    Ok(committed_transition(&state, &mut epoch).await)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImportedHistoryView {
    session_id: String,
    runtime_epoch: String,
    #[serde(flatten)]
    history: ImportedHistory,
}

#[tauri::command]
pub(crate) async fn read_imported_history(
    state: State<'_, AppState>,
    project_id: String,
    chat_id: String,
) -> Result<Option<ImportedHistoryView>, String> {
    let project = SageProjectId::parse(project_id).map_err(|error| error.to_string())?;
    let chat = SageChatId::parse(chat_id).map_err(|error| error.to_string())?;
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let Some(imported) = imported_session(&database.connection(), &project, &chat, true)
            .map_err(|error| error.to_string())?
        else {
            return Ok(None);
        };
        let json = imported.history_json.unwrap_or_default();
        Ok(Some(ImportedHistoryView {
            session_id: imported.session_id,
            runtime_epoch: imported.runtime_epoch.to_string(),
            history: serde_json::from_str(&json).map_err(|error| error.to_string())?,
        }))
    })
    .await
    .map_err(|_| "The imported history could not be read".to_owned())?
}
