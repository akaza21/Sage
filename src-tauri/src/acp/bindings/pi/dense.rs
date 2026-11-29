//! Bounded compaction for structurally dense idless Pi events
//! (`tool_execution_*`, `toolResult` messages, or non-critical telemetry)
//! so oversized tool output never kills an active turn.

use serde_json::{Map, Value, json};

use crate::acp::{
    bindings::adapter::{TRUNCATED_PAYLOAD_SUFFIX, write_bounded_json_preview},
    transport::{Frame, StructuralError},
};

const BOUNDED_PREVIEW_BYTES: usize = 8_192;

pub(super) enum DensePiFrame {
    Compacted(Value),
    IgnoreNonCritical,
}

pub(super) fn try_compact_dense_event(
    frame: &Frame,
    error: StructuralError,
) -> Option<DensePiFrame> {
    if !error.is_density_overflow() {
        return None;
    }
    let mut value: Value = serde_json::from_slice(frame.as_bytes()).ok()?;
    let object = value.as_object_mut()?;
    if object.contains_key("id") {
        return None;
    }
    let kind = object
        .get("type")
        .and_then(Value::as_str)?
        .trim()
        .to_owned();
    if kind.is_empty() || kind.len() > 128 || kind.contains('\0') {
        return None;
    }

    match kind.as_str() {
        "response"
        | "extension_ui_request"
        | "extension_error"
        | "agent_start"
        | "turn_start"
        | "turn_end"
        | "agent_end"
        | "agent_settled" => None,
        "tool_execution_start" | "tool_execution_update" | "tool_execution_end" => {
            compact_tool_execution(object, &kind);
            Some(DensePiFrame::Compacted(value))
        }
        "message_start" | "message_update" | "message_end" => {
            let role = object
                .get("message")
                .and_then(|message| message.get("role"))
                .and_then(Value::as_str);
            if role != Some("toolResult") {
                return None;
            }
            compact_tool_result_message(object, &kind);
            Some(DensePiFrame::Compacted(value))
        }
        other if is_known_critical_pi_event(other) => None,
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

fn is_known_critical_pi_event(kind: &str) -> bool {
    matches!(
        kind,
        "agent_start"
            | "turn_start"
            | "turn_end"
            | "agent_end"
            | "agent_settled"
            | "message_start"
            | "message_update"
            | "message_end"
            | "extension_ui_request"
            | "extension_error"
            | "response"
    )
}

fn compact_tool_execution(object: &mut Map<String, Value>, kind: &str) {
    tracing::warn!(
        pi_event_type = %kind,
        "Compacted structurally dense Pi tool execution event to preserve live turn"
    );
    object.insert("args".to_owned(), Value::Object(Map::new()));
    for key in ["result", "partialResult"] {
        if let Some(payload) = object.get(key) {
            let mut preview = String::new();
            let source = payload.get("content").unwrap_or(payload);
            write_bounded_json_preview(source, &mut preview, BOUNDED_PREVIEW_BYTES);
            if !preview.ends_with(TRUNCATED_PAYLOAD_SUFFIX) {
                preview.push_str(TRUNCATED_PAYLOAD_SUFFIX);
            }
            object.insert(
                key.to_owned(),
                json!({
                    "content": [{ "type": "text", "text": preview }]
                }),
            );
        }
    }
}

fn compact_tool_result_message(object: &mut Map<String, Value>, kind: &str) {
    tracing::warn!(
        pi_event_type = %kind,
        "Compacted structurally dense Pi toolResult message to preserve live turn"
    );
    let Some(message) = object.get_mut("message").and_then(Value::as_object_mut) else {
        return;
    };
    message.remove("details");
    let mut preview = String::new();
    if let Some(content) = message.get("content") {
        write_bounded_json_preview(content, &mut preview, BOUNDED_PREVIEW_BYTES);
    }
    if !preview.ends_with(TRUNCATED_PAYLOAD_SUFFIX) {
        preview.push_str(TRUNCATED_PAYLOAD_SUFFIX);
    }
    message.insert(
        "content".to_owned(),
        json!([{ "type": "text", "text": preview }]),
    );
}
