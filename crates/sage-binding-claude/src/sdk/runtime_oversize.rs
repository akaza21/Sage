use serde_json::{Map, Value};

use super::{ClaudeSdkRuntime, SdkBridge, sdk_frame};
use crate::sdk::bridge::refusal;
pub(super) use sage_acp_core::NoResources;
use sage_acp_core::{
    AdapterBatch, AdapterEgress, AdapterEvent, AdapterRuntimeError, DenseSchema, EgressToken,
    Frame, HarnessReplyKind, MessageFields, OrAdapterError, ResourceMapper, ScannedEnvelope,
    StructuralError, compact_dense_frame, decode_frame,
};

impl ClaudeSdkRuntime {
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
        let reply = refusal(
            request_id,
            "Sage refused an oversized control request exceeding frame size limit",
        );
        AdapterBatch::new(vec![AdapterEvent::Absorbed], vec![rejected(&reply)?]).map(Some)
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
        let (mut sdk, report) =
            compact_dense_frame(frame, error, &DenseSchema::CLAUDE).or_frame()?;
        let sdk_type = sdk.text("type").unwrap_or("unknown").to_owned();
        let subtype = sdk.text("subtype").map(str::to_owned);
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
            return self.absorbed(&sdk);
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
        self.absorbed(&sdk)
    }

    fn absorbed(&mut self, sdk: &Value) -> Result<AdapterBatch, AdapterRuntimeError> {
        let reply = SdkBridge::refusal(sdk);
        let refused = reply.as_ref().map(rejected).transpose()?;
        self.held.split_batch(vec![AdapterEvent::Absorbed], refused)
    }
}

fn rejected(reply: &Value) -> Result<AdapterEgress, AdapterRuntimeError> {
    let token = EgressToken::harness_reply(HarnessReplyKind::Rejected);
    Ok(AdapterEgress::new(sdk_frame(reply)?, token))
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
        if block_obj.text("type") == Some("tool_use")
            && block_obj.get("input").is_some_and(|val| !val.is_object())
        {
            block_obj.insert("input".to_owned(), Value::Object(Map::new()));
        }
    }
}
