use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId},
    scheduler::RuntimeOwner,
};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};

use crate::state::AppState;

use super::{
    ARTIFACT_UPDATED_EVENT, ArtifactCapability, ArtifactToolError, ArtifactUpdatedEventV1,
    mcp_tools::execute_artifact_tool,
};

pub(crate) struct SessionArtifactCapability {
    app: AppHandle,
    project_id: SageProjectId,
    chat_id: SageChatId,
    session_id: SageAgentSessionId,
    runtime_epoch: RuntimeEpoch,
}

impl SessionArtifactCapability {
    pub(crate) fn new(app: AppHandle, owner: &RuntimeOwner) -> Self {
        Self {
            app,
            project_id: owner.project_id.clone(),
            chat_id: owner.chat_id.clone(),
            session_id: owner.session_id.clone(),
            runtime_epoch: owner.runtime_epoch,
        }
    }
}

impl ArtifactCapability for SessionArtifactCapability {
    fn call(&self, tool_name: &str, arguments: Value) -> Result<Value, ArtifactToolError> {
        let state = self.app.state::<AppState>();
        let turn_id = state
            .acp
            .current_browser_owner(&self.project_id, &self.chat_id, &self.session_id)
            .filter(|owner| owner.runtime_epoch == self.runtime_epoch)
            .map(|owner| owner.turn_id.as_str().to_owned());

        let (result, mutation) = execute_artifact_tool(
            state.database.artifacts(),
            self.project_id.as_str(),
            self.chat_id.as_str(),
            turn_id,
            tool_name,
            arguments,
        )?;

        if let Some(mutation) = mutation {
            let auto_open = state
                .settings
                .artifact_preferences()
                .map_or(true, |prefs| prefs.auto_open_artifacts);
            let payload = ArtifactUpdatedEventV1 {
                artifact: mutation.summary,
                open: mutation.open && auto_open,
                is_new: mutation.is_new,
            };
            let _ = self.app.emit_to("main", ARTIFACT_UPDATED_EVENT, &payload);
        }

        Ok(result)
    }
}
