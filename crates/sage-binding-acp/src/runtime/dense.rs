use serde_json::{Map, Value, json};

use sage_acp_core::{DenseSchema, Frame, StructuralError, compact_dense_frame};

const BOUNDED_LOCATIONS_KEEP: usize = 32;

pub(crate) enum DenseAcpFrame {
    Compacted(Value),
    RefuseRequest(Value),
    IgnoreUnprojected,
}

pub(crate) fn try_compact_dense_frame(
    frame: &Frame,
    error: StructuralError,
) -> Option<DenseAcpFrame> {
    let (mut value, report) = compact_dense_frame(frame, error, &DenseSchema::ACP)?;
    let object = value.as_object_mut()?;
    // Response frames (`result` or `error` without `method`) are handled by
    // `discard_invalid_response`, never re-ingested as notifications/requests.
    let method = object.get("method")?.as_str()?.trim().to_owned();
    if method.is_empty() || method.len() > 128 || method.contains('\0') {
        return None;
    }

    // Only allowlist interactive permission & elicitation requests for
    // compacted ingestion. Refuse all other dense `id`-bearing requests (such
    // as `fs/write_text_file`, where compaction would truncate file contents!)
    // cleanly on the reply lane.
    if let Some(id_val) = object.get("id").cloned() {
        if !matches!(
            method.as_str(),
            "session/request_permission" | "elicitation/create"
        ) {
            tracing::warn!(
                acp_method = %method,
                structural_error = error.diagnostic_label(),
                "Refusing structurally dense non-allowlisted ACP request"
            );
            return Some(DenseAcpFrame::RefuseRequest(id_val));
        }
        tracing::warn!(
            acp_method = %method,
            structural_error = error.diagnostic_label(),
            pruned_keys = report.pruned_keys,
            previewed_subtrees = report.previewed_subtrees,
            "Compacted structurally dense ACP request"
        );
        return Some(DenseAcpFrame::Compacted(value));
    }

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

    let params = object.get_mut("params").and_then(Value::as_object_mut)?;
    let update = params.get_mut("update").and_then(Value::as_object_mut)?;
    let update_kind = update
        .get("sessionUpdate")
        .and_then(Value::as_str)?
        .to_owned();

    match update_kind.as_str() {
        "tool_call" | "tool_call_update" => {
            normalize_compacted_tool_update(update, &update_kind);
            Some(DenseAcpFrame::Compacted(value))
        }
        "available_commands_update"
        | "current_mode_update"
        | "config_option_update"
        | "session_info_update"
        | "plan"
        | "async_task_spawned"
        | "async_task_progress"
        | "async_task_state_update"
        | "subagent_spawned"
        | "subagent_state_update"
        | "agent_message_chunk"
        | "agent_thought_chunk"
        | "user_message_chunk"
        | "usage_update" => {
            tracing::warn!(
                acp_session_update = %update_kind,
                structural_error = error.diagnostic_label(),
                "Compacted structurally dense ACP session update"
            );
            Some(DenseAcpFrame::Compacted(value))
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

fn normalize_compacted_tool_update(update: &mut Map<String, Value>, update_kind: &str) {
    tracing::warn!(
        acp_session_update = %update_kind,
        "Compacted structurally dense ACP tool update payload"
    );
    if update.get("rawInput").is_some_and(Value::is_string) {
        update.insert("rawInput".to_owned(), Value::Object(Map::new()));
    }
    if let Some(locations) = update.get_mut("locations").and_then(Value::as_array_mut)
        && locations.len() > BOUNDED_LOCATIONS_KEEP
    {
        locations.truncate(BOUNDED_LOCATIONS_KEEP);
    }
    let preview_from_raw = update
        .get("rawOutput")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if preview_from_raw.is_some() {
        update.remove("rawOutput");
    }
    let content_preview = match update.get("content") {
        Some(Value::String(text)) => Some(text.clone()),
        Some(Value::Array(_)) | Some(Value::Null) | None => None,
        Some(_) => {
            update.remove("content");
            None
        }
    };
    if let Some(preview) = content_preview.or(preview_from_raw)
        && !preview.is_empty()
        && !update.get("content").is_some_and(Value::is_array)
    {
        update.insert(
            "content".to_owned(),
            json!([{ "type": "content", "content": { "type": "text", "text": preview } }]),
        );
    }
}
