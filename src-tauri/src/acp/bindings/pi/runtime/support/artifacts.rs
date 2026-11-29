use serde::Deserialize;
use serde_json::{Value, json};

use crate::acp::artifacts::{ARTIFACT_MCP_FRAME_BYTES, ArtifactToolError, is_artifact_tool};
use crate::acp::bindings::adapter::{AdapterBatch, AdapterRuntimeError, EgressToken};
use crate::acp::bindings::pi::bridge::Refusal;

use super::super::PiRuntime;
use super::bridge::reply;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PiArtifactRequest {
    version: u8,
    tool_call_id: String,
    tool: String,
    #[serde(default)]
    args: Value,
}

impl PiRuntime {
    pub(super) fn ingest_artifact_bridge(
        &mut self,
        id: &str,
        body: &str,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let error_reply = |message: &str| -> Result<AdapterBatch, AdapterRuntimeError> {
            let payload = serde_json::to_string(&json!({ "ok": false, "error": message }))
                .map_err(|_| AdapterRuntimeError::Frame)?;
            AdapterBatch::new(
                Vec::new(),
                vec![reply(id, &payload, EgressToken::protocol_notification())?],
            )
            .map_err(|_| AdapterRuntimeError::Frame)
        };
        if body.len() > ARTIFACT_MCP_FRAME_BYTES {
            return error_reply(Refusal::TooLarge.message());
        }
        let Ok(request) = serde_json::from_str::<PiArtifactRequest>(body) else {
            return error_reply("Invalid artifact tool request payload.");
        };
        if request.version != 1 || !is_artifact_tool(&request.tool) {
            return error_reply("Unsupported Sage artifact tool call.");
        }
        if !self
            .active_turn
            .as_ref()
            .is_some_and(|turn| turn.tools.contains_key(&request.tool_call_id))
        {
            return error_reply("Artifact call must match an active tool execution.");
        }
        let Some(capability) = &self.artifact_capability else {
            return error_reply("Sage artifacts are unavailable in this session.");
        };
        match capability.call(&request.tool, request.args) {
            Ok(result) => {
                let text =
                    serde_json::to_string(&result).map_err(|_| AdapterRuntimeError::Frame)?;
                let payload = serde_json::to_string(&json!({ "ok": true, "text": text }))
                    .map_err(|_| AdapterRuntimeError::Frame)?;
                AdapterBatch::new(
                    Vec::new(),
                    vec![reply(id, &payload, EgressToken::protocol_notification())?],
                )
                .map_err(|_| AdapterRuntimeError::Frame)
            }
            Err(
                ArtifactToolError::InvalidParams(message)
                | ArtifactToolError::Capacity(message)
                | ArtifactToolError::Unavailable(message),
            ) => error_reply(&message),
        }
    }
}
