//! Settings › Harnesses › "Check npm for new harness versions".
//! Main webview only: the guard in `ipc_commands.rs` rejects browser WebViews.

use tauri::{Emitter, Manager, State};

use crate::state::AppState;

#[tauri::command]
pub(crate) async fn harness_update_check(state: State<'_, AppState>) -> Result<bool, String> {
    super::run_settings(state.settings.clone(), |settings| {
        settings.harness_update_check()
    })
    .await
}

/// Turning it on checks now; turning it off drops what earlier checks found,
/// so the harness rows read "not checked" and no update notice stays up.
#[tauri::command]
pub(crate) async fn harness_set_update_check(
    app: tauri::AppHandle,
    enabled: bool,
) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let enabled = state
            .settings
            .set_harness_update_check(enabled)
            .map_err(|error| error.to_string())?;
        if enabled {
            AppState::refresh_harnesses_after_window_shown(app);
        } else {
            state.harnesses.forget_published_releases();
            let _ = app.emit(
                "harness-discovery-changed-v1",
                state.harnesses.onboarding_definitions(),
            );
        }
        Ok(enabled)
    })
    .await
    .map_err(|_| "settings operation stopped unexpectedly".to_owned())?
}
