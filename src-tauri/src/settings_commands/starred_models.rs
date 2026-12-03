//! Tauri commands for reading and toggling starred models per harness binding.

use std::collections::BTreeMap;

use tauri::State;

use crate::state::AppState;

/// Lists all persisted starred model IDs grouped by `bindingId`.
#[tauri::command]
pub(crate) async fn get_starred_models(
    state: State<'_, AppState>,
) -> Result<BTreeMap<String, Vec<String>>, String> {
    super::run_settings(state.settings.clone(), |settings| settings.starred_models()).await
}

/// Persists the starred state of `model_id` for `binding_id` and returns that
/// binding's updated starred model IDs.
#[tauri::command]
pub(crate) async fn set_model_starred(
    state: State<'_, AppState>,
    binding_id: String,
    model_id: String,
    starred: bool,
) -> Result<Vec<String>, String> {
    super::run_settings(state.settings.clone(), move |settings| {
        settings.set_model_starred(
            &binding_id,
            &model_id,
            starred,
            sage_core::time::now_millis(),
        )
    })
    .await
}
