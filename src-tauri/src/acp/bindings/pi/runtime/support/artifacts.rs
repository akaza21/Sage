use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::acp::bindings::adapter::{AdapterBatch, AdapterRuntimeError, EgressToken};
use crate::acp::bindings::pi::bridge::Refusal;
use sage_acp_core::artifacts::{
    ARTIFACT_MCP_FRAME_BYTES, ArtifactCapability, ArtifactStreamTracker, ArtifactToolError,
    is_artifact_tool,
};

use super::super::PiRuntime;
use super::bridge::reply;

const MAX_TRACKED_STREAMS: usize = 4;

#[derive(Default)]
pub(in crate::acp::bindings::pi::runtime) struct PiArtifactStream {
    tracker: ArtifactStreamTracker,
    indices: BTreeMap<u64, String>,
    tool_names: BTreeMap<String, &'static str>,
    saw_delta: BTreeSet<String>,
    flushed_on_toolcall_end: BTreeSet<String>,
}

impl PiArtifactStream {
    pub(in crate::acp::bindings::pi::runtime) fn clear(&mut self) {
        self.tracker.clear();
        self.indices.clear();
        self.tool_names.clear();
        self.saw_delta.clear();
        self.flushed_on_toolcall_end.clear();
    }

    pub(super) fn tracks_index(&self, content_index: u64) -> bool {
        self.indices.contains_key(&content_index)
    }

    pub(super) fn has_indices(&self) -> bool {
        !self.indices.is_empty()
    }

    pub(super) fn tracks_tool(&self, tool_call_id: &str) -> bool {
        self.tool_names.contains_key(tool_call_id)
    }

    pub(super) fn was_flushed(&self, tool_call_id: &str) -> bool {
        self.flushed_on_toolcall_end.contains(tool_call_id)
    }

    pub(super) fn clear_indices(&mut self) {
        self.indices.clear();
    }

    pub(super) fn start_indexed(
        &mut self,
        content_index: u64,
        tool_call_id: String,
        tool_name: &'static str,
    ) {
        if !self.tracker.start_tool(&tool_call_id, tool_name) {
            return;
        }
        if self.indices.len() < MAX_TRACKED_STREAMS || self.indices.contains_key(&content_index) {
            self.indices.insert(content_index, tool_call_id.clone());
        }
        if self.tool_names.len() < MAX_TRACKED_STREAMS
            || self.tool_names.contains_key(&tool_call_id)
        {
            self.tool_names.insert(tool_call_id.clone(), tool_name);
        }
        self.saw_delta.remove(&tool_call_id);
        self.flushed_on_toolcall_end.remove(&tool_call_id);
    }

    pub(super) fn push_indexed_delta(
        &mut self,
        content_index: u64,
        delta: &str,
        capability: &dyn ArtifactCapability,
    ) {
        let Some(tool_call_id) = self.indices.get(&content_index).cloned() else {
            return;
        };
        if self.saw_delta.len() < MAX_TRACKED_STREAMS {
            self.saw_delta.insert(tool_call_id.clone());
        }
        self.tracker
            .push_json_delta(&tool_call_id, delta, Some(capability));
    }

    pub(super) fn finish_indexed(
        &mut self,
        content_index: Option<u64>,
        tool_call_id: &str,
        tool_name: &'static str,
        arguments: Option<&Value>,
        capability: &dyn ArtifactCapability,
    ) {
        if let Some(index) = content_index {
            self.indices.remove(&index);
        }
        if self.saw_delta.remove(tool_call_id) {
            self.tracker.finish_tool(tool_call_id, Some(capability));
        } else if let Some(args) = arguments {
            observe_args(&mut self.tracker, tool_call_id, tool_name, args, capability);
            self.tracker.finish_tool(tool_call_id, Some(capability));
        } else {
            self.tracker.finish_tool(tool_call_id, Some(capability));
        }
        self.tool_names.remove(tool_call_id);
        if self.flushed_on_toolcall_end.len() < MAX_TRACKED_STREAMS {
            self.flushed_on_toolcall_end.insert(tool_call_id.to_owned());
        }
    }

    pub(super) fn observe_execution_start(
        &mut self,
        tool_call_id: &str,
        tool_name: &'static str,
        args: Option<&Value>,
        capability: &dyn ArtifactCapability,
    ) {
        if self.tool_names.len() < MAX_TRACKED_STREAMS || self.tool_names.contains_key(tool_call_id)
        {
            self.tool_names.insert(tool_call_id.to_owned(), tool_name);
        }
        if self.flushed_on_toolcall_end.contains(tool_call_id) {
            return;
        }
        if let Some(args) = args {
            observe_args(&mut self.tracker, tool_call_id, tool_name, args, capability);
        } else {
            self.tracker.start_tool(tool_call_id, tool_name);
        }
    }

    pub(super) fn observe_execution_update(
        &mut self,
        tool_call_id: &str,
        tool_name: Option<&'static str>,
        args: Option<&Value>,
        capability: &dyn ArtifactCapability,
    ) {
        let Some(effective_name) = tool_name.or_else(|| self.tool_names.get(tool_call_id).copied())
        else {
            return;
        };
        if let Some(args) = args {
            self.flushed_on_toolcall_end.remove(tool_call_id);
            observe_args(
                &mut self.tracker,
                tool_call_id,
                effective_name,
                args,
                capability,
            );
        }
    }

    pub(super) fn finish_execution(
        &mut self,
        tool_call_id: &str,
        capability: &dyn ArtifactCapability,
    ) {
        self.tool_names.remove(tool_call_id);
        self.saw_delta.remove(tool_call_id);
        self.flushed_on_toolcall_end.remove(tool_call_id);
        self.tracker.finish_tool(tool_call_id, Some(capability));
    }
}

fn observe_args(
    tracker: &mut ArtifactStreamTracker,
    tool_call_id: &str,
    tool_name: &'static str,
    args: &Value,
    capability: &dyn ArtifactCapability,
) {
    match args {
        Value::Object(_) => {
            tracker.observe_raw_input(tool_call_id, tool_name, args, Some(capability));
        }
        Value::String(raw) => {
            if let Ok(parsed @ Value::Object(_)) = serde_json::from_str::<Value>(raw) {
                tracker.observe_raw_input(tool_call_id, tool_name, &parsed, Some(capability));
            } else if tracker.start_tool(tool_call_id, tool_name) {
                tracker.push_json_delta(tool_call_id, raw, Some(capability));
            }
        }
        _ => {}
    }
}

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
