use serde_json::{Map, Value, json};

use sage_acp_core::{DenseSchema, Frame, StructuralError, compact_dense_frame};

pub(super) enum DensePiFrame {
    Compacted(Value),
    CancelUiRequest(String),
    IgnoreNonCritical,
}

pub(super) fn cancel_ui_batch(
    id: &str,
) -> Result<sage_acp_core::AdapterBatch, sage_acp_core::AdapterRuntimeError> {
    let bytes = serde_json::to_vec(&json!({
        "type": "extension_ui_response",
        "id": id,
        "cancelled": true
    }))
    .map_err(|_| sage_acp_core::AdapterRuntimeError::Frame)?;
    let outbound = sage_acp_core::OutboundFrame::new(bytes)
        .map_err(|_| sage_acp_core::AdapterRuntimeError::Frame)?;
    sage_acp_core::AdapterBatch::new(
        vec![sage_acp_core::AdapterEvent::IgnoredLate],
        vec![sage_acp_core::AdapterEgress::new(
            outbound,
            sage_acp_core::EgressToken::harness_reply(sage_acp_core::HarnessReplyKind::Rejected),
        )],
    )
}

pub(super) fn try_compact_dense_event(
    frame: &Frame,
    error: StructuralError,
) -> Option<DensePiFrame> {
    let (mut value, report) = compact_dense_frame(frame, error, &DenseSchema::PI)?;
    let object = value.as_object_mut()?;
    let kind = object
        .get("type")
        .and_then(Value::as_str)?
        .trim()
        .to_owned();
    if kind.is_empty() || kind.len() > 128 || kind.contains('\0') {
        return None;
    }

    match kind.as_str() {
        "response" | "extension_error" => None,
        "extension_ui_request" => {
            let id = object
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty() && id.len() <= 512)?;
            tracing::warn!(
                structural_error = error.diagnostic_label(),
                "Auto-cancelling structurally dense Pi extension_ui_request"
            );
            Some(DensePiFrame::CancelUiRequest(id.to_owned()))
        }
        "tool_execution_start" | "tool_execution_update" | "tool_execution_end" => {
            normalize_tool_execution(object, &kind, report.previewed_subtrees);
            Some(DensePiFrame::Compacted(value))
        }
        "message_start" | "message_update" | "message_end" => {
            normalize_message_event(object, &kind);
            Some(DensePiFrame::Compacted(value))
        }
        "agent_start" | "turn_start" | "turn_end" | "agent_end" | "agent_settled" => {
            tracing::warn!(
                pi_event_type = %kind,
                structural_error = error.diagnostic_label(),
                "Compacted structurally dense Pi turn lifecycle event"
            );
            Some(DensePiFrame::Compacted(value))
        }
        other => {
            tracing::warn!(
                pi_event_type = %other,
                structural_error = error.diagnostic_label(),
                "Skipped structurally dense non-critical Pi event to preserve live turn"
            );
            Some(DensePiFrame::IgnoreNonCritical)
        }
    }
}

fn normalize_tool_execution(object: &mut Map<String, Value>, kind: &str, previewed: usize) {
    tracing::warn!(
        pi_event_type = %kind,
        previewed_subtrees = previewed,
        "Compacted structurally dense Pi tool execution event to preserve live turn"
    );
    if object.get("args").is_some_and(|val| !val.is_object()) {
        object.insert("args".to_owned(), Value::Object(Map::new()));
    }
    for key in ["result", "partialResult"] {
        if let Some(Value::String(preview)) = object.get(key).cloned() {
            object.insert(
                key.to_owned(),
                json!({ "content": [{ "type": "text", "text": preview }] }),
            );
        } else if let Some(obj) = object.get_mut(key).and_then(Value::as_object_mut)
            && let Some(Value::String(preview)) = obj.get("content").cloned()
        {
            obj.insert(
                "content".to_owned(),
                json!([{ "type": "text", "text": preview }]),
            );
        }
    }
}

fn normalize_message_event(object: &mut Map<String, Value>, kind: &str) {
    tracing::warn!(
        pi_event_type = %kind,
        "Compacted structurally dense Pi message event to preserve live turn"
    );
    let Some(message) = object.get_mut("message").and_then(Value::as_object_mut) else {
        return;
    };
    message.remove("details");
    if let Some(Value::String(preview)) = message.get("content").cloned() {
        message.insert(
            "content".to_owned(),
            json!([{ "type": "text", "text": preview }]),
        );
    }
}
