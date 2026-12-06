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
