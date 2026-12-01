//! Voice dictation preference IPC commands (main webview only).

use tauri::{AppHandle, Manager, State};

use crate::{settings_store::VoicePreferences, state::AppState, voice_input::VoiceInputState};

#[tauri::command]
pub(crate) fn get_voice_preferences(
    state: State<'_, AppState>,
) -> Result<VoicePreferences, String> {
    state
        .settings
        .voice_preferences()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) fn set_voice_preferences(
    app: AppHandle,
    state: State<'_, AppState>,
    preferences: VoicePreferences,
) -> Result<VoicePreferences, String> {
    let saved = state
        .settings
        .set_voice_preferences(preferences)
        .map_err(|error| error.to_string())?;
    if let Some(voice) = app.try_state::<VoiceInputState>() {
        voice.sweep_idle_with_timeout(saved.idle_unload_secs);
    }
    Ok(saved)
}
