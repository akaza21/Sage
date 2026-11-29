use serde_json::{Map, Value};

use super::{ClaudeSdkRuntime, SdkBridge, sdk_frame};
use crate::acp::{
    bindings::{
        adapter::{
            AdapterBatch, AdapterBatchBuilder, AdapterEgress, AdapterEvent, AdapterRuntimeError,
            EgressToken, ResourceMapper, TRUNCATED_PAYLOAD_SUFFIX, write_bounded_json_preview,
        },
        claude::wire::decode_frame,
    },
    transport::{Frame, StructuralError},
};

const BOUNDED_PREVIEW_BYTES: usize = 8_192;

/// Paths in a frame read without its structure checks are not mapped into
/// the project; they show as unavailable.
pub(super) struct NoResources;

impl ResourceMapper for NoResources {
    fn map_existing(
        &self,
        _absolute_path: &str,
    ) -> Result<
        sage_acp_protocol::intent::SafeResourceRef,
        sage_acp_protocol::intent::UnavailableResourceReason,
    > {
        Err(sage_acp_protocol::intent::UnavailableResourceReason::Foreign)
    }
}

impl ClaudeSdkRuntime {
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
        if !error.is_density_overflow() {
            return Err(AdapterRuntimeError::Frame);
        }
        let mut sdk: Value =
            serde_json::from_slice(frame.as_bytes()).map_err(|_| AdapterRuntimeError::Frame)?;
        let object = sdk.as_object_mut().ok_or(AdapterRuntimeError::Frame)?;
        let sdk_type = object
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        let subtype = object
            .get("subtype")
            .and_then(Value::as_str)
            .map(str::to_owned);
        tracing::warn!(
            claude_sdk_type = %sdk_type,
            claude_sdk_subtype = ?subtype,
            structural_error = error.diagnostic_label(),
            "Compacting structurally dense Claude SDK frame"
        );
        object.remove("tool_use_result");
        object.remove("tool_result_meta");
        let reduced = serde_json::to_vec(&sdk).map_err(|_| AdapterRuntimeError::Frame)?;
        if let Ok(sdk) = decode_frame(&reduced) {
            return self.ingest_sdk(sdk, resources);
        }
        if compact_dense_sdk_message_content(&mut sdk)
            && let Ok(compacted) = serde_json::to_vec(&sdk)
            && let Ok(sdk) = decode_frame(&compacted)
        {
            return self.ingest_sdk(sdk, resources);
        }
        if let Some(essentials) = SdkBridge::essentials(&sdk)
            && let Ok(essentials) = serde_json::to_vec(&essentials)
            && let Ok(sdk) = decode_frame(&essentials)
        {
            return self.ingest_sdk(sdk, resources);
        }
        let mut batch = AdapterBatchBuilder::new();
        if let Some(reply) = SdkBridge::refusal(&sdk) {
            batch.push_egress(AdapterEgress::new(
                sdk_frame(&reply)?,
                EgressToken::settling(),
            ))?;
        }
        batch.push_event(AdapterEvent::Absorbed)?;
        Ok(batch.finish())
    }
}

fn compact_dense_sdk_message_content(sdk: &mut Value) -> bool {
    let Some(content) = sdk
        .pointer_mut("/message/content")
        .and_then(Value::as_array_mut)
    else {
        return false;
    };
    content.truncate(32);
    for block in content {
        let Some(block_obj) = block.as_object_mut() else {
            continue;
        };
        match block_obj.get("type").and_then(Value::as_str) {
            Some("tool_result") => {
                if let Some(inner) = block_obj.get("content") {
                    let mut preview = String::new();
                    write_bounded_json_preview(inner, &mut preview, BOUNDED_PREVIEW_BYTES);
                    if !preview.ends_with(TRUNCATED_PAYLOAD_SUFFIX) {
                        preview.push_str(TRUNCATED_PAYLOAD_SUFFIX);
                    }
                    block_obj.insert("content".to_owned(), Value::String(preview));
                }
            }
            Some("tool_use") => {
                block_obj.insert("input".to_owned(), Value::Object(Map::new()));
            }
            Some("text") => {
                if let Some(Value::String(text)) = block_obj.get_mut("text")
                    && text.len() > BOUNDED_PREVIEW_BYTES
                {
                    let mut end = BOUNDED_PREVIEW_BYTES;
                    while end > 0 && !text.is_char_boundary(end) {
                        end -= 1;
                    }
                    text.truncate(end);
                    text.push_str(TRUNCATED_PAYLOAD_SUFFIX);
                }
            }
            _ => {}
        }
    }
    true
}
