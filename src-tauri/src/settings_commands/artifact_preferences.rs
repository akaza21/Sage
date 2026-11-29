use tauri::State;

use crate::{settings_store::ArtifactPreferences, state::AppState};

#[tauri::command]
pub(crate) fn get_artifact_preferences(
    state: State<'_, AppState>,
) -> Result<ArtifactPreferences, String> {
    state
        .settings
        .artifact_preferences()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) fn set_artifact_preferences(
    state: State<'_, AppState>,
    preferences: ArtifactPreferences,
) -> Result<ArtifactPreferences, String> {
    state
        .settings
        .set_artifact_preferences(preferences)
        .map_err(|error| error.to_string())
}
