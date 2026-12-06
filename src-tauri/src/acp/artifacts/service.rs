use std::sync::OnceLock;

use rusqlite::OptionalExtension;
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId},
    scheduler::RuntimeOwner,
};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};

use crate::state::AppState;

use sage_acp_core::artifacts::{
    ARTIFACT_STREAM_EVENT, ARTIFACT_UPDATED_EVENT, ArtifactCapability, ArtifactStreamEventV1,
    ArtifactToolError, ArtifactUpdatedEventV1, mcp_tools::execute_artifact_tool,
};

pub(crate) fn harness_label_for_binding(binding_id: &str) -> String {
    let lower = binding_id.trim().to_ascii_lowercase();
    if lower.contains("claude") {
        "Claude".to_owned()
    } else if lower.contains("codex") {
        "Codex".to_owned()
    } else if lower == "pi" || lower.starts_with("pi-") || lower.starts_with("pi_") {
        "Pi".to_owned()
    } else if lower.contains("opencode") {
        "OpenCode".to_owned()
    } else if lower.contains("antigravity") {
        "Antigravity".to_owned()
    } else if lower.is_empty() {
        "Agent".to_owned()
    } else {
        let mut chars = lower.chars();
        match chars.next() {
            Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
            None => "Agent".to_owned(),
        }
    }
}

pub(crate) struct SessionArtifactCapability {
    app: AppHandle,
    project_id: SageProjectId,
    chat_id: SageChatId,
    session_id: SageAgentSessionId,
    runtime_epoch: RuntimeEpoch,
    harness_label: OnceLock<String>,
}

impl SessionArtifactCapability {
    pub(crate) fn new(app: AppHandle, owner: &RuntimeOwner) -> Self {
        Self {
            app,
            project_id: owner.project_id.clone(),
            chat_id: owner.chat_id.clone(),
            session_id: owner.session_id.clone(),
            runtime_epoch: owner.runtime_epoch,
            harness_label: OnceLock::new(),
        }
    }

    fn resolve_harness_label(&self, state: &AppState) -> String {
        self.harness_label
            .get_or_init(|| {
                let binding_id: Option<String> = state
                    .database
                    .connection()
                    .query_row(
                        "SELECT binding_id FROM agent_sessions WHERE id = ?1",
                        rusqlite::params![self.session_id.as_str()],
                        |row| row.get(0),
                    )
                    .optional()
                    .ok()
                    .flatten();
                binding_id
                    .as_deref()
                    .map(harness_label_for_binding)
                    .unwrap_or_else(|| "Agent".to_owned())
            })
            .clone()
    }

    fn auto_open_enabled(&self, state: &AppState) -> bool {
        state
            .settings
            .artifact_preferences()
            .map_or(true, |prefs| prefs.auto_open_artifacts)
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
            let auto_open = self.auto_open_enabled(&state);
            let harness_label = Some(self.resolve_harness_label(&state));
            let payload = ArtifactUpdatedEventV1 {
                artifact: mutation.summary,
                open: mutation.open && auto_open,
                is_new: mutation.is_new,
                harness_label,
                active_block_text: mutation.active_block_text,
                active_section_offset: mutation.active_section_offset,
                streaming: false,
            };
            let _ = self.app.emit_to("main", ARTIFACT_UPDATED_EVENT, &payload);
        }

        Ok(result)
    }

    fn emit_stream(&self, mut event: ArtifactStreamEventV1) {
        let state = self.app.state::<AppState>();
        let auto_open = self.auto_open_enabled(&state);
        event.project_id = self.project_id.as_str().to_owned();
        event.chat_id = self.chat_id.as_str().to_owned();
        if event.harness_label.is_none() {
            event.harness_label = Some(self.resolve_harness_label(&state));
        }
        event.open = event.open && auto_open;
        let _ = self.app.emit_to("main", ARTIFACT_STREAM_EVENT, &event);
    }

    fn read_latest_content(&self, artifact_id: &str) -> Option<String> {
        let state = self.app.state::<AppState>();
        state
            .database
            .artifacts()
            .read_artifact(
                self.project_id.as_str(),
                self.chat_id.as_str(),
                artifact_id,
                None,
            )
            .ok()
            .map(|record| record.content)
    }
}

#[cfg(test)]
#[test]
fn harness_labels_follow_binding_ids() {
    assert_eq!(harness_label_for_binding("claude-sdk"), "Claude");
    assert_eq!(harness_label_for_binding("codex"), "Codex");
    assert_eq!(harness_label_for_binding("pi-native"), "Pi");
    assert_eq!(harness_label_for_binding("opencode"), "OpenCode");
    assert_eq!(harness_label_for_binding("antigravity"), "Antigravity");
}
