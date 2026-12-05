use tauri::{AppHandle, Manager, State};

pub(crate) mod agent_chat_split;
pub(crate) mod agent_rail_view;
pub(crate) mod artifact_preferences;
pub(crate) mod browser_developer;
pub(crate) mod browser_download_folder;
pub(crate) mod browser_preferences;
pub(crate) mod chat_read_marks;
pub(crate) mod custom_acp_agents;
pub(crate) mod harness_overrides;
pub(crate) mod harness_update_check;
pub(crate) mod local_host;
pub(crate) mod new_chat_defaults;
pub(crate) mod starred_models;
pub(crate) mod title_preferences;
pub(crate) mod voice;

use crate::workbench_persistence::store::WorkbenchStore;
use crate::{
    settings_store::{EditorSettings, SessionAccessModes, SettingsStore, UiAppearance},
    state::AppState,
};

pub(crate) async fn run_settings<T, E>(
    settings: SettingsStore,
    work: impl FnOnce(SettingsStore) -> Result<T, E> + Send + 'static,
) -> Result<T, String>
where
    T: Send + 'static,
    E: std::fmt::Display + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(move || work(settings).map_err(|error| error.to_string()))
        .await
        .map_err(|_| "settings operation stopped unexpectedly".to_owned())?
}

#[tauri::command]
pub async fn get_terminal_dock_visible(state: State<'_, AppState>) -> Result<bool, String> {
    run_settings(state.settings.clone(), |settings| {
        settings.terminal_dock_visible()
    })
    .await
}

#[tauri::command]
pub async fn set_terminal_dock_visible(
    state: State<'_, AppState>,
    visible: bool,
) -> Result<bool, String> {
    run_settings(state.settings.clone(), move |settings| {
        settings.set_terminal_dock_visible(visible)
    })
    .await
}

/// The stored layout reaches the WebView with the bootstrap reply; this
/// stores a change and answers the clamped record.
#[tauri::command]
pub async fn set_workbench_layout(
    state: State<'_, AppState>,
    layout: crate::settings_store::WorkbenchLayout,
) -> Result<crate::settings_store::WorkbenchLayout, String> {
    run_settings(state.settings.clone(), move |settings| {
        settings.set_workbench_layout(layout)
    })
    .await
}

pub(crate) fn access_preferences(
    state: &AppState,
) -> sage_core::error::AppResult<SessionAccessModes> {
    if !state.settings.pending_access_migration()? {
        return state.settings.session_access_modes();
    }
    let snapshot = state
        .database
        .bootstrap_snapshot_with_catalog(&state.harnesses)?;
    let binding = snapshot
        .session_id
        .and(snapshot.selected_harness_id)
        .and_then(|id| {
            state
                .acp
                .binding_registry()
                .for_harness(&id)
                .map(|record| record.binding_id())
        });
    state.settings.migrate_session_access_modes(binding)
}

#[tauri::command]
pub async fn get_editor_settings(state: State<'_, AppState>) -> Result<EditorSettings, String> {
    run_settings(state.settings.clone(), |settings| {
        settings.editor_settings()
    })
    .await
}

#[tauri::command]
pub async fn set_editor_settings(
    state: State<'_, AppState>,
    changes: std::collections::BTreeMap<String, serde_json::Value>,
) -> Result<EditorSettings, String> {
    run_settings(state.settings.clone(), move |settings| {
        settings.set_editor_settings(&changes)
    })
    .await
}

#[tauri::command]
pub async fn get_session_access_modes(app: AppHandle) -> Result<SessionAccessModes, String> {
    tauri::async_runtime::spawn_blocking(move || {
        access_preferences(&app.state::<AppState>()).map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| "settings operation stopped unexpectedly".to_owned())?
}

#[tauri::command]
pub async fn set_session_access_modes(
    state: State<'_, AppState>,
    modes: SessionAccessModes,
) -> Result<SessionAccessModes, String> {
    run_settings(state.settings.clone(), move |settings| {
        settings.set_session_access_modes(&modes)
    })
    .await
}

#[tauri::command]
pub async fn get_ui_appearance(state: State<'_, AppState>) -> Result<UiAppearance, String> {
    run_settings(state.settings.clone(), |settings| settings.ui_appearance()).await
}

pub(crate) fn apply_window_theme(window: &tauri::Window, theme: crate::settings_store::UiTheme) {
    let native = match theme {
        crate::settings_store::UiTheme::Dark => Some(tauri::Theme::Dark),
        crate::settings_store::UiTheme::Light => Some(tauri::Theme::Light),
        crate::settings_store::UiTheme::System => None,
    };
    let _ = window.set_theme(native);
}

#[tauri::command]
pub async fn set_ui_appearance(
    window: tauri::Window,
    state: State<'_, AppState>,
    appearance: UiAppearance,
) -> Result<UiAppearance, String> {
    let saved = run_settings(state.settings.clone(), move |settings| {
        settings.set_ui_appearance(appearance)
    })
    .await?;
    apply_window_theme(&window, saved.theme);
    Ok(saved)
}

#[cfg(test)]
mod tests {
    #[test]
    fn set_ui_appearance_accepts_multi_webview_hosts() {
        let source = include_str!("settings_commands.rs");
        let signature = source
            .split_once("pub async fn set_ui_appearance(")
            .unwrap()
            .1
            .split_once(')')
            .unwrap()
            .0;
        assert!(
            signature.contains("window: tauri::Window,"),
            "set_ui_appearance must inject the owning Window, not a WebviewWindow"
        );
    }
}
