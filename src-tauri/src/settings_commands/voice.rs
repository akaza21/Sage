//! Voice dictation preference IPC commands (main webview only).

use tauri::{AppHandle, Manager};

use crate::{settings_store::VoicePreferences, state::AppState, voice_input::VoiceInputState};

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
