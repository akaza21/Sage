//! Bounded compaction for structurally dense idless ACP notifications
//! (primarily `session/update` tool calls carrying giant `rawInput`/`rawOutput`
//! or `_meta` trees), keeping protocol/permission/mode updates strict.

use serde_json::{Map, Value, json};

use crate::acp::{
    bindings::adapter::{TRUNCATED_PAYLOAD_SUFFIX, write_bounded_json_preview},
    transport::{Frame, StructuralError},
};

const BOUNDED_PREVIEW_BYTES: usize = 8_192;
const BOUNDED_LOCATIONS_KEEP: usize = 32;

pub(in crate::acp::bindings) enum DenseAcpFrame {
    Compacted(Value),
    IgnoreUnprojected,
}

pub(in crate::acp::bindings) fn try_compact_dense_notification(
    frame: &Frame,
    error: StructuralError,
) -> Option<DenseAcpFrame> {
    if !error.is_density_overflow() {
        return None;
    }
    let mut value: Value = serde_json::from_slice(frame.as_bytes()).ok()?;
    let object = value.as_object_mut()?;
    if object.contains_key("id") || object.contains_key("result") || object.contains_key("error") {
        return None;
    }
    let method = object
        .get("method")
        .and_then(Value::as_str)?
        .trim()
        .to_owned();
    if method.is_empty() || method.len() > 128 || method.contains('\0') {
        return None;
    }
    let params = object.get_mut("params").and_then(Value::as_object_mut)?;

    if method != "session/update" {
        if method.starts_with("session/") {
            return None;
        }
        tracing::warn!(
            acp_method = %method,
            structural_error = error.diagnostic_label(),
            "Skipped structurally dense unknown ACP notification"
        );
        return Some(DenseAcpFrame::IgnoreUnprojected);
    }

    let update = params.get_mut("update").and_then(Value::as_object_mut)?;
    let update_kind = update
        .get("sessionUpdate")
        .and_then(Value::as_str)?
        .to_owned();
    match update_kind.as_str() {
        "available_commands_update"
        | "current_mode_update"
        | "config_option_update"
        | "session_info_update"
        | "plan" => None,
        "tool_call" | "tool_call_update" => {
            compact_acp_tool_update(update, &update_kind);
            Some(DenseAcpFrame::Compacted(value))
        }
        "agent_message_chunk" | "agent_thought_chunk" | "user_message_chunk" => {
            prune_update_meta(update);
            if matches!(
                update
                    .get("content")
                    .and_then(|c| c.get("type"))
                    .and_then(Value::as_str),
                Some("text")
            ) {
                Some(DenseAcpFrame::Compacted(value))
            } else {
                None
            }
        }
        _ => {
            tracing::warn!(
                acp_session_update = %update_kind,
                structural_error = error.diagnostic_label(),
                "Skipped structurally dense unrecognized ACP sessionUpdate"
            );
            Some(DenseAcpFrame::IgnoreUnprojected)
        }
    }
}

fn compact_acp_tool_update(update: &mut Map<String, Value>, update_kind: &str) {
    tracing::warn!(
        acp_session_update = %update_kind,
        "Compacted structurally dense ACP tool update payload"
    );
    update.insert("rawInput".to_owned(), Value::Object(Map::new()));
    if let Some(locations) = update.get_mut("locations").and_then(Value::as_array_mut)
        && locations.len() > BOUNDED_LOCATIONS_KEEP
    {
        locations.truncate(BOUNDED_LOCATIONS_KEEP);
    }
    prune_update_meta(update);

    let mut preview = String::new();
    if let Some(raw_output) = update.get("rawOutput") {
        write_bounded_json_preview(raw_output, &mut preview, BOUNDED_PREVIEW_BYTES);
    } else if let Some(content) = update.get("content") {
        write_bounded_json_preview(content, &mut preview, BOUNDED_PREVIEW_BYTES);
    }
    update.remove("rawOutput");
    if preview.is_empty() {
        update.remove("content");
    } else {
        if !preview.ends_with(TRUNCATED_PAYLOAD_SUFFIX) {
            preview.push_str(TRUNCATED_PAYLOAD_SUFFIX);
        }
        update.insert(
            "content".to_owned(),
            json!([{ "type": "content", "content": { "type": "text", "text": preview } }]),
        );
    }
}

fn prune_update_meta(update: &mut Map<String, Value>) {
    let Some(meta) = update.get("_meta").and_then(Value::as_object) else {
        return;
    };
    let mut kept = Map::new();
    for key in ["complete", "toolName"] {
        if let Some(v) = meta.get(key)
            && (v.is_boolean() || v.as_str().is_some_and(|s| s.len() <= 128))
        {
            kept.insert(key.to_owned(), v.clone());
        }
    }
    for nested_key in ["claudeCode", "opencode"] {
        if let Some(name) = meta
            .get(nested_key)
            .and_then(|v| v.get("toolName"))
            .and_then(Value::as_str)
            .filter(|s| s.len() <= 128)
        {
            kept.insert(nested_key.to_owned(), json!({ "toolName": name }));
        }
    }
    update.insert("_meta".to_owned(), Value::Object(kept));
}
