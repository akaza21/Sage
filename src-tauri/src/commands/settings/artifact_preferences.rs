use tauri::State;

use crate::state::AppState;
use sage_workbench_store::settings_store::ArtifactPreferences;

#[tauri::command]
pub(crate) async fn get_artifact_preferences(
    state: State<'_, AppState>,
) -> Result<ArtifactPreferences, String> {
    super::run_settings(state.settings.clone(), |settings| {
        settings.artifact_preferences()
    })
    .await
}

#[tauri::command]
pub(crate) async fn set_artifact_preferences(
    state: State<'_, AppState>,
    preferences: ArtifactPreferences,
) -> Result<ArtifactPreferences, String> {
    super::run_settings(state.settings.clone(), move |settings| {
        settings.set_artifact_preferences(preferences)
    })
    .await
}
