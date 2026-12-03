//! Main webview only: the guard in `ipc_commands.rs` rejects browser WebViews.

use tauri::State;

use crate::{
    settings_store::{ChatReadMark, ChatReadMarkWrite, ChatReadMarks},
    state::AppState,
};

#[tauri::command]
pub(crate) async fn chat_read_marks(state: State<'_, AppState>) -> Result<ChatReadMarks, String> {
    super::run_settings(state.settings.clone(), |settings| {
        settings.chat_read_marks()
    })
    .await
}

/// Finding the rail's chats reads the project database, so it runs off the
/// main thread.
#[tauri::command]
pub(crate) async fn chat_mark_read(
    state: State<'_, AppState>,
    mark: ChatReadMark,
) -> Result<ChatReadMarkWrite, String> {
    let database = state.database.clone();
    let settings = state.settings.clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::chat_read_state::mark_read(&database, &settings, &mark)
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) async fn chat_mark_unread(
    state: State<'_, AppState>,
    chat_id: String,
) -> Result<(), String> {
    super::run_settings(state.settings.clone(), move |settings| {
        settings.mark_chat_unread(&chat_id)
    })
    .await
}
