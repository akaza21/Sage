//! The record is closed (`deny_unknown_fields`), so a renderer can store
//! nothing but the listed choices, and no reply carries a URL, cookie or
//! password.
//! Main webview only: the guard in `ipc_commands.rs` rejects browser WebViews.

use tauri::State;

use crate::{settings_store::BrowserPreferences, state::AppState};

#[tauri::command]
pub(crate) async fn browser_preferences(
    state: State<'_, AppState>,
) -> Result<BrowserPreferences, String> {
    super::run_settings(state.settings.clone(), |settings| {
        settings.browser_preferences()
    })
    .await
}

#[tauri::command]
pub(crate) async fn browser_set_preferences(
    state: State<'_, AppState>,
    preferences: BrowserPreferences,
) -> Result<BrowserPreferences, String> {
    super::run_settings(state.settings.clone(), move |settings| {
        settings.set_browser_preferences(preferences)
    })
    .await
}
