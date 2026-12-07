use tauri::State;

use crate::state::AppState;
use sage_workbench_store::settings_store::AgentRailView;

#[tauri::command]
pub(crate) async fn agent_rail_view(state: State<'_, AppState>) -> Result<AgentRailView, String> {
    super::run_settings(state.settings.clone(), |settings| {
        settings.agent_rail_view()
    })
    .await
}

#[tauri::command]
pub(crate) async fn agent_rail_set_view(
    state: State<'_, AppState>,
    view: AgentRailView,
) -> Result<AgentRailView, String> {
    super::run_settings(state.settings.clone(), move |settings| {
        settings.set_agent_rail_view(view)
    })
    .await
}
