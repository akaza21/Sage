use tauri::{AppHandle, Manager};

use crate::{state::AppState, voice_input::VoiceInputState};
use sage_workbench_store::settings_store::VoicePreferences;

#[tauri::command]
pub(crate) async fn set_voice_preferences(
    app: AppHandle,
    preferences: VoicePreferences,
) -> Result<VoicePreferences, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let saved = app
            .state::<AppState>()
            .settings
            .set_voice_preferences(preferences)
            .map_err(|error| error.to_string())?;
        if let Some(voice) = app.try_state::<VoiceInputState>() {
            voice.sweep_idle_with_timeout(saved.idle_unload_secs);
        }
        Ok(saved)
    })
    .await
    .map_err(|_| "settings operation stopped unexpectedly".to_owned())?
}
