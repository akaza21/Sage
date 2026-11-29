//! Tauri commands for reading and toggling starred models per harness binding.

use std::collections::BTreeMap;

use tauri::State;

use crate::state::AppState;

/// Lists all persisted starred model IDs grouped by `bindingId`.
#[tauri::command]
pub(crate) fn get_starred_models(
    state: State<'_, AppState>,
) -> Result<BTreeMap<String, Vec<String>>, String> {
    state
        .settings
        .starred_models()
        .map_err(|error| error.to_string())
}

/// Persists the starred state of `model_id` for `binding_id` and returns that
/// binding's updated starred model IDs.
#[tauri::command]
pub(crate) fn set_model_starred(
    state: State<'_, AppState>,
    binding_id: String,
    model_id: String,
    starred: bool,
) -> Result<Vec<String>, String> {
    state
        .settings
        .set_model_starred(
            &binding_id,
            &model_id,
            starred,
            sage_core::time::now_millis(),
        )
        .map_err(|error| error.to_string())
}
