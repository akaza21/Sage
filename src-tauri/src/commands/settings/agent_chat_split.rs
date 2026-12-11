use tauri::State;

use crate::state::AppState;
use sage_domain::chat::AgentChatSplit;
use sage_ui_model::{
    AgentChatSplitIntent, AgentChatSplitTransition, normalize_agent_chat_split,
    reduce_agent_chat_split,
};

#[tauri::command]
pub(crate) async fn get_agent_chat_split(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Option<AgentChatSplit>, String> {
    super::run_settings(state.settings.clone(), move |settings| {
        sage_core::error::AppResult::Ok(
            settings
                .agent_chat_split(&project_id)?
                .and_then(normalize_agent_chat_split),
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn apply_agent_chat_split_intent(
    state: State<'_, AppState>,
    project_id: String,
    intent: AgentChatSplitIntent,
) -> Result<AgentChatSplitTransition, String> {
    super::run_settings(state.settings.clone(), move |settings| {
        let current = settings.agent_chat_split(&project_id)?;
        let transition = reduce_agent_chat_split(&project_id, current.as_ref(), intent);
        if transition.changed {
            match &transition.pair {
                Some(pair) => {
                    settings.set_agent_chat_split(pair.clone())?;
                }
                None => {
                    settings.clear_agent_chat_split(&project_id)?;
                }
            }
        }
        sage_core::error::AppResult::Ok(transition)
    })
    .await
}
