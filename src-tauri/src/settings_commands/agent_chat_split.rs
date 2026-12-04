//! Main webview only: the guard in `ipc_commands.rs` rejects browser WebViews.

use tauri::State;

use crate::{settings_store::AgentChatSplit, state::AppState};

#[tauri::command]
pub(crate) async fn get_agent_chat_split(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Option<AgentChatSplit>, String> {
    super::run_settings(state.settings.clone(), move |settings| {
        settings.agent_chat_split(&project_id)
    })
    .await
}

#[tauri::command]
pub(crate) async fn set_agent_chat_split(
    state: State<'_, AppState>,
    record: AgentChatSplit,
) -> Result<AgentChatSplit, String> {
    super::run_settings(state.settings.clone(), move |settings| {
        settings.set_agent_chat_split(record)
    })
    .await
}

#[tauri::command]
pub(crate) async fn clear_agent_chat_split(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<(), String> {
    super::run_settings(state.settings.clone(), move |settings| {
        settings.clear_agent_chat_split(&project_id)
    })
    .await
}
