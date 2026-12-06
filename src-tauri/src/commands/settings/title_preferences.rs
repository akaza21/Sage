use tauri::State;

use crate::{settings_store::TitlePreferences, state::AppState};

#[tauri::command]
pub(crate) async fn get_title_preferences(
    state: State<'_, AppState>,
) -> Result<TitlePreferences, String> {
    super::run_settings(state.settings.clone(), |settings| {
        settings.title_preferences()
    })
    .await
}

#[tauri::command]
pub(crate) async fn set_title_preferences(
    state: State<'_, AppState>,
    preferences: TitlePreferences,
) -> Result<TitlePreferences, String> {
    super::run_settings(state.settings.clone(), move |settings| {
        settings.set_title_preferences(preferences)
    })
    .await
}
