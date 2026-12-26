use serde_json::{Map, Value, json};

use sage_core::limits::LIMITS;
use sage_core::text::truncate_utf8;

use super::{
    CodexAdapter, IngressDisposition, IngressError, notifications::CHILD_ITEM_KINDS, support::text,
    unprojected,
};
use sage_acp_core::{
    DenseSchema, MessageFields, TRUNCATED_PAYLOAD_SUFFIX, compact_dense_value,
    write_bounded_json_preview,
};

const BOUNDED_PREVIEW_BYTES: usize = 8_192;
const BOUNDED_ARRAY_KEEP: usize = 32;
const BOUNDED_FILE_CHANGES_KEEP: usize = 128;

pub(super) fn compact_dense_notification(
    value: &mut Value,
    adapter: &mut CodexAdapter,
) -> Result<Option<IngressDisposition>, IngressError> {
    let object = value.as_object_mut().ok_or(IngressError::Malformed)?;
    if object.contains_key("result") || object.contains_key("error") {
        return Err(IngressError::Malformed);
    }
    let method = text(object, "method", LIMITS.wire.method_bytes as usize)?.to_owned();
    if let Some(wire_id) = object.get("id") {
        // Only allowlist approval requests for compacted ingestion (where user
        // reviews the summary and no compacted input is echoed back). Refuse
        // all other dense `id`-bearing requests (such as dynamic `item/tool/call`,
        // `requestUserInput`, or elicitation) cleanly on the reply lane.
        if !matches!(
            method.as_str(),
            "item/commandExecution/requestApproval"
                | "item/fileChange/requestApproval"
                | "item/permissions/requestApproval"
                | "execCommandApproval"
                | "applyPatchApproval"
        ) {
            tracing::warn!(
                codex_method = %method,
                "Refusing structurally dense non-approval Codex server request"
            );
            return refuse_dense(wire_id).map(Some);
        }
        compact_dense_value(value, &DenseSchema::CODEX);
        tracing::warn!(
            codex_method = %method,
            "Compacted structurally dense Codex approval request"
        );
        return Ok(None);
    }
    let params = object_mut(object, "params").ok_or(IngressError::Malformed)?;
    let thread = params.text("threadId");
    let is_bound_child = thread.is_some_and(|thread| adapter.is_bound_child_thread(thread));
    if !is_bound_child
        && thread.is_some_and(|thread| adapter.ignore_unbound_thread_notification(thread))
    {
        tracing::warn!(
            codex_method = %method,
            "Ignored structurally dense notification on unbound child Codex thread"
        );
        return Ok(Some(IngressDisposition::IgnoredLate));
    }

    match method.as_str() {
        "turn/started" | "turn/completed" => {
            if let Some(turn) = object_mut(params, "turn") {
                turn.insert("items".to_owned(), Value::Array(Vec::new()));
                if let Some(err) = object_mut(turn, "error") {
                    err.remove("misalignment");
                    clip_string_field(err, "additionalDetails", BOUNDED_PREVIEW_BYTES);
                    clip_string_field(err, "message", BOUNDED_PREVIEW_BYTES);
                }
            }
            tracing::warn!(
                codex_method = %method,
                "Stripped oversized turn.items from Codex turn lifecycle notification"
            );
        }
        "item/started" | "item/completed" => {
            let item = object_mut(params, "item").ok_or(IngressError::Malformed)?;
            compact_item_payload(item, is_bound_child, &method);
        }
        "turn/plan/updated" => clip_list(params, "plan", BOUNDED_FILE_CHANGES_KEEP),
        "skills/changed" => params.clear(),
        "hook/started" | "hook/completed" => {
            if let Some(run) = object_mut(params, "run") {
                clip_list(run, "entries", BOUNDED_ARRAY_KEEP);
            }
        }
        other if !is_critical_projected_notification(other) => {
            tracing::warn!(
                codex_method = %other,
                "Skipped structurally dense Codex notification"
            );
            return unprojected(other).map(Some);
        }
        _ => {
            compact_dense_value(value, &DenseSchema::CODEX);
        }
    }
    Ok(None)
}

pub(super) fn refuse_dense(wire_id: &Value) -> Result<IngressDisposition, IngressError> {
    let bytes = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": wire_id,
        "error": {"code": -32000, "message": "Dense request refused"}
    }))
    .map_err(|_| IngressError::Malformed)?;
    Ok(IngressDisposition::AutoDeclineServerRequest { bytes })
}

fn object_mut<'a>(
    object: &'a mut Map<String, Value>,
    key: &str,
) -> Option<&'a mut Map<String, Value>> {
    object.get_mut(key)?.as_object_mut()
}

fn clip_list(object: &mut Map<String, Value>, key: &str, keep: usize) {
    if let Some(list) = object.get_mut(key).and_then(Value::as_array_mut) {
        list.truncate(keep);
    }
}

fn keep_only_identity(item: &mut Map<String, Value>) {
    let [kind, id] = ["type", "id"].map(|key| item.text(key).unwrap_or_default().to_owned());
    item.clear();
    item.insert("type".to_owned(), Value::String(kind));
    item.insert("id".to_owned(), Value::String(id));
}

fn is_critical_projected_notification(method: &str) -> bool {
    matches!(
        method,
        "thread/started"
            | "thread/closed"
            | "thread/status/changed"
            | "thread/archived"
            | "thread/unarchived"
            | "error"
            | "serverRequest/resolved"
            | "item/agentMessage/delta"
            | "item/plan/delta"
            | "item/reasoning/summaryTextDelta"
            | "item/reasoning/textDelta"
            | "item/reasoning/summaryPartAdded"
            | "item/commandExecution/outputDelta"
            | "item/commandExecution/terminalInteraction"
    )
}

fn compact_item_payload(item: &mut Map<String, Value>, is_bound_child: bool, method: &str) {
    let kind = item.text("type").map(str::to_owned).unwrap_or_default();
    if is_bound_child && !CHILD_ITEM_KINDS.contains(&kind.as_str()) {
        tracing::warn!(
            codex_method = %method,
            child_item_kind = %kind,
            "Stripped dense payload from unprojected Codex child-thread item"
        );
        keep_only_identity(item);
        return;
    }

    tracing::warn!(
        codex_method = %method,
        item_kind = %kind,
        is_bound_child,
        "Compacted structurally dense Codex item payload to preserve live session"
    );

    match kind.as_str() {
        "mcpToolCall" => {
            item.insert("arguments".to_owned(), json!({}));
            item.remove("mcpAppUi");
            item.remove("appContext");
            if let Some(result) = item.get("result") {
                let shown = result
                    .get("structuredContent")
                    .or_else(|| result.get("content"))
                    .unwrap_or(result);
                let content = json!([{ "type": "text", "text": truncated_preview(shown) }]);
                item.insert("result".to_owned(), json!({ "content": content }));
            }
        }
        "dynamicToolCall" => {
            item.insert("arguments".to_owned(), json!({}));
            if let Some(items) = item.get("contentItems") {
                let content = json!([{ "type": "inputText", "text": truncated_preview(items) }]);
                item.insert("contentItems".to_owned(), content);
            }
        }
        "webSearch" => {
            if let Some(action) = object_mut(item, "action") {
                clip_list(action, "queries", 16);
            }
            item.retain(|key, _| {
                matches!(key.as_str(), "id" | "type" | "query" | "status" | "action")
            });
        }
        "commandExecution" => {
            item.insert("commandActions".to_owned(), Value::Array(Vec::new()));
            clip_string_field(item, "aggregatedOutput", BOUNDED_PREVIEW_BYTES);
        }
        "fileChange" => clip_list(item, "changes", BOUNDED_FILE_CHANGES_KEEP),
        "reasoning" => {
            for key in ["summary", "content"] {
                if let Some(list) = item.get(key) {
                    let text = preview(list);
                    item.insert(key.to_owned(), json!([text]));
                }
            }
        }
        "agentMessage" | "userMessage" => {
            if let Some(content) = item.get("content") {
                let content = json!([{ "type": "text", "text": preview(content) }]);
                item.insert("content".to_owned(), content);
            }
        }
        "plan" => clip_list(item, "steps", BOUNDED_ARRAY_KEEP),
        "collabAgentToolCall" | "subAgentActivity" => {
            clip_list(item, "receiverThreadIds", BOUNDED_ARRAY_KEEP);
            if let Some(states) = object_mut(item, "agentsStates") {
                let mut kept = 0..BOUNDED_ARRAY_KEEP;
                states.retain(|_, _| kept.next().is_some());
            }
            item.remove("prompt");
        }
        _ => keep_only_identity(item),
    }
}

fn preview(value: &Value) -> String {
    let mut preview = String::new();
    write_bounded_json_preview(value, &mut preview, BOUNDED_PREVIEW_BYTES);
    preview
}

fn truncated_preview(value: &Value) -> String {
    let mut preview = preview(value);
    if !preview.ends_with(TRUNCATED_PAYLOAD_SUFFIX) {
        preview.push_str(TRUNCATED_PAYLOAD_SUFFIX);
    }
    preview
}

fn clip_string_field(map: &mut Map<String, Value>, key: &str, max_bytes: usize) {
    let Some(Value::String(text)) = map.get_mut(key) else {
        return;
    };
    if text.len() <= max_bytes {
        return;
    }
    truncate_utf8(text, max_bytes);
    text.push_str(TRUNCATED_PAYLOAD_SUFFIX);
}
