use tauri::State;

use crate::{settings_store::TitlePreferences, state::AppState};

#[tauri::command]
pub(crate) fn get_title_preferences(
    state: State<'_, AppState>,
) -> Result<TitlePreferences, String> {
    state
        .settings
        .title_preferences()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) fn set_title_preferences(
    state: State<'_, AppState>,
    preferences: TitlePreferences,
) -> Result<TitlePreferences, String> {
    state
        .settings
        .set_title_preferences(preferences)
        .map_err(|error| error.to_string())
}
