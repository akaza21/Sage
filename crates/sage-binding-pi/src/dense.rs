use serde_json::{Map, Value, json};

use crate::runtime::ui_response;
use sage_acp_core::{
    AdapterBatch, AdapterEgress, AdapterEvent, AdapterRuntimeError, DenseSchema, EgressToken,
    Frame, HarnessReplyKind, MessageFields, StructuralError, compact_dense_frame,
};

pub(super) enum DensePiFrame {
    Compacted(Value),
    CancelUiRequest(String),
    IgnoreNonCritical,
}

pub(super) fn cancel_ui_batch(id: &str) -> Result<AdapterBatch, AdapterRuntimeError> {
    let token = EgressToken::harness_reply(HarnessReplyKind::Rejected);
    let refusal = AdapterEgress::new(ui_response(id, "cancelled", true)?, token);
    AdapterBatch::new(vec![AdapterEvent::IgnoredLate], vec![refusal])
}

pub(super) fn try_compact_dense_event(
    frame: &Frame,
    error: StructuralError,
) -> Option<DensePiFrame> {
    let (mut value, _) = compact_dense_frame(frame, error, &DenseSchema::PI)?;
    let object = value.as_object_mut()?;
    let kind = object.text("type")?.trim().to_owned();
    if kind.is_empty() || kind.len() > 128 || kind.contains('\0') {
        return None;
    }
    let (kept, did) = match kind.as_str() {
        "response" | "extension_error" => return None,
        "extension_ui_request" => {
            let id = object
                .text("id")
                .filter(|id| !id.is_empty() && id.len() <= 512)?;
            (DensePiFrame::CancelUiRequest(id.to_owned()), "cancelled")
        }
        "tool_execution_start" | "tool_execution_update" | "tool_execution_end" => {
            normalize_tool_execution(object);
            (DensePiFrame::Compacted(value), "compacted")
        }
        "message_start" | "message_update" | "message_end" => {
            if let Some(message) = object.get_mut("message").and_then(Value::as_object_mut) {
                message.remove("details");
                preview_to_blocks(message);
            }
            (DensePiFrame::Compacted(value), "compacted")
        }
        "agent_start" | "turn_start" | "turn_end" | "agent_end" | "agent_settled" => {
            (DensePiFrame::Compacted(value), "compacted")
        }
        _ => (DensePiFrame::IgnoreNonCritical, "skipped"),
    };
    tracing::warn!(
        pi_event_type = %kind,
        structural_error = error.diagnostic_label(),
        did,
        "A structurally dense Pi event was cut down to preserve the live turn"
    );
    Some(kept)
}

fn normalize_tool_execution(object: &mut Map<String, Value>) {
    if let Some(args) = object.get_mut("args").filter(|args| !args.is_object()) {
        *args = json!({});
    }
    for key in ["result", "partialResult"] {
        match object.get_mut(key) {
            Some(result @ Value::String(_)) => {
                *result = json!({"content": [{"type": "text", "text": result.take()}]});
            }
            Some(Value::Object(result)) => preview_to_blocks(result),
            _ => {}
        }
    }
}

fn preview_to_blocks(object: &mut Map<String, Value>) {
    if let Some(content @ Value::String(_)) = object.get_mut("content") {
        *content = json!([{"type": "text", "text": content.take()}]);
    }
}
