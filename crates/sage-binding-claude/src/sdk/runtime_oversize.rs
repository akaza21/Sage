use std::sync::Arc;

use serde_json::{Map, Value, json};

use super::{ClaudeSdkRuntime, SdkBridge, sdk_frame};
use crate::sdk::bridge::BridgeEvent;
pub(super) use sage_acp_core::NoResources;
use sage_acp_core::{
    AdapterBatch, AdapterEgress, AdapterEvent, AdapterRuntimeError, DenseSchema, EgressToken,
    Frame, HarnessReplyKind, ResourceMapper, ScannedEnvelope, StructuralError, compact_dense_frame,
    decode_frame,
};

impl ClaudeSdkRuntime {
    pub(super) fn handle_artifact_stream_event(&mut self, event: BridgeEvent) {
        let capability = self.mcp.artifact_capability().map(Arc::as_ref);
        match event {
            BridgeEvent::ToolInputStart { id, name } => {
                self.artifact_stream.start_tool(&id, &name);
            }
            BridgeEvent::ToolInputDelta { id, partial_json } => {
                self.artifact_stream
                    .push_json_delta(&id, &partial_json, capability);
            }
            BridgeEvent::ToolInputStop { id } => {
                self.artifact_stream.finish_tool(&id, capability);
            }
            _ => {}
        }
    }

    pub(super) fn note_oversize_notification(
        &mut self,
        method: Option<sage_acp_core::BoundedMethodTag>,
        bytes: u64,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        tracing::warn!(
            method = method.as_ref().map_or("unknown", |m| m.as_str()),
            bytes,
            "Claude SDK skipped an oversized stream-json event"
        );
        Ok(None)
    }

    pub(super) fn refuse_oversized_control_request(
        &mut self,
        envelope: &ScannedEnvelope,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        let Some(request_id) = envelope.id.as_ref().and_then(|id| id.as_str()) else {
            return Ok(None);
        };
        tracing::warn!(
            method = envelope
                .method
                .as_ref()
                .map_or("control_request", |m| m.as_str()),
            bytes = envelope.bytes,
            "Claude SDK refusing oversized control_request exceeding frame size limit"
        );
        let reply = json!({
            "type": "control_response",
            "response": {
                "subtype": "error",
                "request_id": request_id,
                "error": "Sage refused an oversized control request exceeding frame size limit",
            }
        });
        let egress = AdapterEgress::new(
            sdk_frame(&reply)?,
            EgressToken::harness_reply(HarnessReplyKind::Rejected),
        );
        AdapterBatch::new(vec![AdapterEvent::Absorbed], vec![egress]).map(Some)
    }

    pub(super) fn ingest_oversize(
        &mut self,
        frame: &Frame,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.ingest_oversize_with_resources(frame, StructuralError::ArrayTooLarge, &NoResources)
    }

    pub(super) fn ingest_oversize_with_resources(
        &mut self,
        frame: &Frame,
        error: StructuralError,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let (mut sdk, report) = compact_dense_frame(frame, error, &DenseSchema::CLAUDE)
            .ok_or(AdapterRuntimeError::Frame)?;
        let sdk_type = sdk
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        let subtype = sdk
            .get("subtype")
            .and_then(Value::as_str)
            .map(str::to_owned);
        tracing::warn!(
            claude_sdk_type = %sdk_type,
            claude_sdk_subtype = ?subtype,
            structural_error = error.diagnostic_label(),
            pruned_keys = report.pruned_keys,
            previewed_subtrees = report.previewed_subtrees,
            "Compacted structurally dense Claude SDK frame"
        );
        if sdk_type == "control_request" {
            // Never ingest a compacted `control_request`: compaction previews
            // `request.input` into a string, and approving it would echo back
            // a corrupted `updatedInput`. Always refuse on the reply lane.
            let mut egress = Vec::new();
            if let Some(reply) = SdkBridge::refusal(&sdk) {
                egress.push(AdapterEgress::new(
                    sdk_frame(&reply)?,
                    EgressToken::harness_reply(HarnessReplyKind::Rejected),
                ));
            }
            return self.held.split_batch(vec![AdapterEvent::Absorbed], egress);
        }
        if let Some(obj) = sdk.as_object_mut() {
            obj.remove("tool_use_result");
            obj.remove("tool_result_meta");
        }
        normalize_compacted_sdk_content(&mut sdk);
        if let Ok(batch) = self.ingest_sdk(sdk.clone(), resources) {
            return Ok(batch);
        }
        if let Some(essentials) = SdkBridge::essentials(&sdk)
            && let Ok(encoded) = serde_json::to_vec(&essentials)
            && let Ok(decoded) = decode_frame(&encoded)
            && let Ok(batch) = self.ingest_sdk(decoded, resources)
        {
            return Ok(batch);
        }
        let mut egress = Vec::new();
        if let Some(reply) = SdkBridge::refusal(&sdk) {
            egress.push(AdapterEgress::new(
                sdk_frame(&reply)?,
                EgressToken::harness_reply(HarnessReplyKind::Rejected),
            ));
        }
        self.held.split_batch(vec![AdapterEvent::Absorbed], egress)
    }
}

fn normalize_compacted_sdk_content(sdk: &mut Value) {
    let Some(content) = sdk
        .pointer_mut("/message/content")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for block in content {
        let Some(block_obj) = block.as_object_mut() else {
            continue;
        };
        if block_obj.get("type").and_then(Value::as_str) == Some("tool_use")
            && block_obj.get("input").is_some_and(|val| !val.is_object())
        {
            block_obj.insert("input".to_owned(), Value::Object(Map::new()));
        }
    }
}
