//! Bounded downgrade/compaction for valid idless Codex notifications whose
//! payload density exceeds wire structural bounds (`ArrayTooLarge`, `ObjectTooLarge`,
//! `Nodes`, `Depth`, `DecodedKeyTooLarge`). Syntax, duplicate-key, batch, root-type,
//! server-request, and correlated-response checks remain fail-closed.

use serde_json::{Map, Value, json};

use sage_core::limits::LIMITS;

use super::{CodexAdapter, IngressError, record_unprojected};
use crate::acp::bindings::adapter::{TRUNCATED_PAYLOAD_SUFFIX, write_bounded_json_preview};

const BOUNDED_PREVIEW_BYTES: usize = 8_192;
const BOUNDED_ARRAY_KEEP: usize = 32;
const BOUNDED_FILE_CHANGES_KEEP: usize = 128;

pub(super) enum DenseOutcome {
    Ingest,
    IgnoreUnprojected,
}

/// Attempts to compact a valid, idless Codex notification `Value` that exceeded a
/// structural density limit (`ArrayTooLarge`, `ObjectTooLarge`, `Nodes`, `Depth`,
/// or `DecodedKeyTooLarge`).
///
/// Returns `None` when the frame is NOT an idless notification (e.g. a JSON-RPC
/// response or server request), or `Some(Err(..))` when critical structural
/// invariants are malformed.
pub(super) fn compact_dense_notification(
    value: &mut Value,
    adapter: &mut CodexAdapter,
) -> Option<Result<DenseOutcome, IngressError>> {
    let object = value.as_object_mut()?;
    if object.contains_key("id") || object.contains_key("result") || object.contains_key("error") {
        return None;
    }
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        return Some(Err(IngressError::Malformed));
    };
    if method.is_empty()
        || method.len() > LIMITS.wire.method_bytes as usize
        || method.contains('\0')
    {
        return Some(Err(IngressError::Malformed));
    }
    let method_owned = method.to_owned();
    let Some(params) = object.get_mut("params").and_then(Value::as_object_mut) else {
        return Some(Err(IngressError::Malformed));
    };

    let thread = params
        .get("threadId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if let Some(thread_id) = thread.as_deref()
        && !adapter.is_bound_child_thread(thread_id)
        && adapter.ignore_unbound_thread_notification(thread_id)
    {
        tracing::warn!(
            codex_method = %method_owned,
            "Ignored structurally dense notification on unbound child Codex thread"
        );
        return Some(Ok(DenseOutcome::IgnoreUnprojected));
    }

    match method_owned.as_str() {
        "turn/started" | "turn/completed" => {
            if let Some(turn) = params.get_mut("turn").and_then(Value::as_object_mut) {
                turn.insert("items".to_owned(), Value::Array(Vec::new()));
                if let Some(err) = turn.get_mut("error").and_then(Value::as_object_mut) {
                    err.remove("misalignment");
                    clip_string_field(err, "additionalDetails", BOUNDED_PREVIEW_BYTES);
                    clip_string_field(err, "message", BOUNDED_PREVIEW_BYTES);
                }
            }
            tracing::warn!(
                codex_method = %method_owned,
                "Stripped oversized turn.items from Codex turn lifecycle notification"
            );
            Some(Ok(DenseOutcome::Ingest))
        }
        "item/started" | "item/completed" => {
            let Some(item) = params.get_mut("item").and_then(Value::as_object_mut) else {
                return Some(Err(IngressError::Malformed));
            };
            let is_bound_child = thread
                .as_deref()
                .is_some_and(|thread_id| adapter.is_bound_child_thread(thread_id));
            compact_item_payload(item, is_bound_child, &method_owned);
            Some(Ok(DenseOutcome::Ingest))
        }
        "turn/plan/updated" => {
            if let Some(plan) = params.get_mut("plan").and_then(Value::as_array_mut)
                && plan.len() > BOUNDED_FILE_CHANGES_KEEP
            {
                plan.truncate(BOUNDED_FILE_CHANGES_KEEP);
            }
            Some(Ok(DenseOutcome::Ingest))
        }
        "skills/changed" => {
            params.clear();
            Some(Ok(DenseOutcome::Ingest))
        }
        "hook/started" | "hook/completed" => {
            compact_hook_params(params);
            Some(Ok(DenseOutcome::Ingest))
        }
        // Known unprojected / legacy / progress notifications that never create
        // durable transcript items can be skipped cleanly with a diagnostic.
        other if is_skippable_dense_notification(other) => {
            record_unprojected(other);
            tracing::warn!(
                codex_method = %other,
                "Skipped structurally dense non-critical Codex notification"
            );
            Some(Ok(DenseOutcome::IgnoreUnprojected))
        }
        // Unrecognized notification methods default to IgnoredLate in Codex; do not let
        // dense unprojected payloads tear down active sessions.
        unknown if !is_critical_projected_notification(unknown) => {
            record_unprojected(unknown);
            tracing::warn!(
                codex_method = %unknown,
                "Skipped structurally dense unrecognized Codex notification"
            );
            Some(Ok(DenseOutcome::IgnoreUnprojected))
        }
        _ => {
            // Even on projected notifications (deltas/status/etc.), prune oversized auxiliary
            // subtrees so bounded core fields still validate when possible.
            prune_excess_containers(params);
            Some(Ok(DenseOutcome::Ingest))
        }
    }
}

fn is_skippable_dense_notification(method: &str) -> bool {
    method.starts_with("rawResponseItem/")
        || method.starts_with("codex/event/")
        || matches!(
            method,
            "turn/diff/updated"
                | "fs/changed"
                | "item/fileChange/outputDelta"
                | "item/fileChange/patchUpdated"
                | "item/mcpToolCall/progress"
                | "thread/tokenUsage/updated"
                | "thread/compacted"
                | "thread/name/updated"
                | "thread/realtime/started"
                | "thread/realtime/closed"
                | "thread/realtime/error"
                | "account/updated"
                | "account/rateLimits/updated"
                | "account/login/completed"
                | "model/rerouted"
                | "deprecationNotice"
                | "configWarning"
                | "windows/worldWritableWarning"
                | "windowsSandbox/setupCompleted"
        )
        || method.starts_with("mcpServer/")
        || method.starts_with("fuzzyFileSearch/")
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
            | "turn/started"
            | "turn/completed"
            | "turn/plan/updated"
            | "item/started"
            | "item/completed"
            | "item/agentMessage/delta"
            | "item/plan/delta"
            | "item/reasoning/summaryTextDelta"
            | "item/reasoning/textDelta"
            | "item/reasoning/summaryPartAdded"
            | "item/commandExecution/outputDelta"
            | "item/commandExecution/terminalInteraction"
            | "hook/started"
            | "hook/completed"
    )
}

fn compact_item_payload(item: &mut Map<String, Value>, is_bound_child: bool, method: &str) {
    let kind = item
        .get("type")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_default();
    let item_id = item
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_default();

    if is_bound_child
        && !matches!(
            kind.as_str(),
            "commandExecution" | "fileChange" | "reasoning" | "agentMessage" | "userMessage"
        )
    {
        tracing::warn!(
            codex_method = %method,
            child_item_kind = %kind,
            "Stripped dense payload from unprojected Codex child-thread item"
        );
        item.clear();
        item.insert("type".to_owned(), Value::String(kind));
        item.insert("id".to_owned(), Value::String(item_id));
        return;
    }

    tracing::warn!(
        codex_method = %method,
        item_kind = %kind,
        is_bound_child,
        "Compacted structurally dense Codex item payload to preserve live session"
    );

    match kind.as_str() {
        "mcpToolCall" => compact_mcp_tool_item(item),
        "dynamicToolCall" => compact_dynamic_tool_item(item),
        "webSearch" => {
            if let Some(action) = item.get_mut("action").and_then(Value::as_object_mut)
                && let Some(queries) = action.get_mut("queries").and_then(Value::as_array_mut)
                && queries.len() > 16
            {
                queries.truncate(16);
            }
            prune_map_to_scalar_and_small_strings(
                item,
                &["id", "type", "query", "status", "action"],
            );
        }
        "commandExecution" => {
            item.insert("commandActions".to_owned(), Value::Array(Vec::new()));
            clip_string_field(item, "aggregatedOutput", BOUNDED_PREVIEW_BYTES);
        }
        "fileChange" => {
            if let Some(changes) = item.get_mut("changes").and_then(Value::as_array_mut)
                && changes.len() > BOUNDED_FILE_CHANGES_KEEP
            {
                changes.truncate(BOUNDED_FILE_CHANGES_KEEP);
            }
        }
        "reasoning" => {
            compact_text_list_field(item, "summary");
            compact_text_list_field(item, "content");
        }
        "agentMessage" | "userMessage" => {
            compact_message_content(item);
        }
        "plan" => {
            if let Some(steps) = item.get_mut("steps").and_then(Value::as_array_mut)
                && steps.len() > BOUNDED_ARRAY_KEEP
            {
                steps.truncate(BOUNDED_ARRAY_KEEP);
            }
        }
        "collabAgentToolCall" | "subAgentActivity" => {
            if let Some(receivers) = item
                .get_mut("receiverThreadIds")
                .and_then(Value::as_array_mut)
                && receivers.len() > BOUNDED_ARRAY_KEEP
            {
                receivers.truncate(BOUNDED_ARRAY_KEEP);
            }
            if let Some(states) = item.get_mut("agentsStates").and_then(Value::as_object_mut)
                && states.len() > BOUNDED_ARRAY_KEEP
            {
                let keys: Vec<String> = states.keys().skip(BOUNDED_ARRAY_KEEP).cloned().collect();
                for k in keys {
                    states.remove(&k);
                }
            }
            item.remove("prompt");
        }
        _ => {
            item.clear();
            item.insert("type".to_owned(), Value::String(kind));
            item.insert("id".to_owned(), Value::String(item_id));
        }
    }
}

fn compact_mcp_tool_item(item: &mut Map<String, Value>) {
    item.insert("arguments".to_owned(), Value::Object(Map::new()));
    item.remove("mcpAppUi");
    item.remove("appContext");
    if let Some(result) = item.get("result") {
        let mut preview = String::new();
        if let Some(structured) = result.get("structuredContent") {
            write_bounded_json_preview(structured, &mut preview, BOUNDED_PREVIEW_BYTES);
        } else if let Some(content) = result.get("content") {
            write_bounded_json_preview(content, &mut preview, BOUNDED_PREVIEW_BYTES);
        } else {
            write_bounded_json_preview(result, &mut preview, BOUNDED_PREVIEW_BYTES);
        }
        if !preview.ends_with(TRUNCATED_PAYLOAD_SUFFIX) {
            preview.push_str(TRUNCATED_PAYLOAD_SUFFIX);
        }
        item.insert(
            "result".to_owned(),
            json!({
                "content": [{ "type": "text", "text": preview }]
            }),
        );
    }
}

fn compact_dynamic_tool_item(item: &mut Map<String, Value>) {
    item.insert("arguments".to_owned(), Value::Object(Map::new()));
    if let Some(items) = item.get("contentItems") {
        let mut preview = String::new();
        write_bounded_json_preview(items, &mut preview, BOUNDED_PREVIEW_BYTES);
        if !preview.ends_with(TRUNCATED_PAYLOAD_SUFFIX) {
            preview.push_str(TRUNCATED_PAYLOAD_SUFFIX);
        }
        item.insert(
            "contentItems".to_owned(),
            json!([{ "type": "inputText", "text": preview }]),
        );
    }
}

fn compact_text_list_field(item: &mut Map<String, Value>, key: &str) {
    let Some(list) = item.get(key) else {
        return;
    };
    let mut preview = String::new();
    write_bounded_json_preview(list, &mut preview, BOUNDED_PREVIEW_BYTES);
    item.insert(key.to_owned(), Value::Array(vec![Value::String(preview)]));
}

fn compact_message_content(item: &mut Map<String, Value>) {
    if item.get("content").is_none() {
        return;
    }
    let mut preview = String::new();
    if let Some(content) = item.get("content") {
        write_bounded_json_preview(content, &mut preview, BOUNDED_PREVIEW_BYTES);
    }
    item.insert(
        "content".to_owned(),
        json!([{ "type": "text", "text": preview }]),
    );
}

fn compact_hook_params(params: &mut Map<String, Value>) {
    if let Some(run) = params.get_mut("run").and_then(Value::as_object_mut)
        && let Some(entries) = run.get_mut("entries").and_then(Value::as_array_mut)
        && entries.len() > BOUNDED_ARRAY_KEEP
    {
        entries.truncate(BOUNDED_ARRAY_KEEP);
    }
}

fn prune_map_to_scalar_and_small_strings(map: &mut Map<String, Value>, keep: &[&str]) {
    let keys: Vec<String> = map
        .keys()
        .filter(|key| !keep.contains(&key.as_str()))
        .cloned()
        .collect();
    for k in keys {
        map.remove(&k);
    }
}

fn prune_excess_containers(map: &mut Map<String, Value>) {
    for value in map.values_mut() {
        match value {
            Value::Array(arr) if arr.len() > BOUNDED_ARRAY_KEEP => {
                arr.truncate(BOUNDED_ARRAY_KEEP);
            }
            Value::Object(obj) if obj.len() > BOUNDED_ARRAY_KEEP => {
                let extra: Vec<String> = obj.keys().skip(BOUNDED_ARRAY_KEEP).cloned().collect();
                for k in extra {
                    obj.remove(&k);
                }
            }
            _ => {}
        }
    }
}

fn clip_string_field(map: &mut Map<String, Value>, key: &str, max_bytes: usize) {
    let Some(Value::String(text)) = map.get_mut(key) else {
        return;
    };
    if text.len() <= max_bytes {
        return;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text.push_str(TRUNCATED_PAYLOAD_SUFFIX);
}
