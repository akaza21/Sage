use serde_json::{Map, Value};

use sage_acp_protocol::{
    codex_protocol::ChildTextRole,
    intent::{ExternalId, NormalizedPayload},
    lifecycle::{ItemLifecycle, ToolState, TurnState},
};

use super::{PromptTerminal, usage};

pub(super) fn is_async_launch_ack(text: &str) -> bool {
    let t = text.trim();
    t.contains("Async agent launched")
        || t.contains("launched in the background")
        || (t.starts_with('{')
            && t.len() < 400
            && t.contains("\"conversationId\"")
            && !t.contains("\"report\""))
}

pub(super) fn extract_collaboration_output(update: &Map<String, Value>) -> Option<String> {
    if let Some(t) = update
        .get("rawOutput")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        return Some(t.to_owned());
    }
    if let Some(obj) = update.get("rawOutput").and_then(Value::as_object)
        && let Some(t) = ["result", "output", "report", "summary", "text", "message"]
            .iter()
            .find_map(|k| {
                obj.get(*k)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
            })
    {
        return Some(t.to_owned());
    }
    let joined: Vec<&str> = update
        .get("content")
        .and_then(Value::as_array)?
        .iter()
        .filter_map(|e| {
            e.get("text")
                .or_else(|| e.pointer("/content/text"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|t| !t.is_empty())
        })
        .collect();
    (!joined.is_empty()).then(|| joined.join("\n"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AdapterEvent {
    Item {
        external_key: ExternalId,
        lifecycle: ItemLifecycle,
        tool_state: Option<ToolState>,
        payload: NormalizedPayload,
    },
    ChildThreadItem {
        external_key: ExternalId,
        lifecycle: ItemLifecycle,
        payload: NormalizedPayload,
        child_thread_id: ExternalId,
    },
    ChildLiveItem {
        child_thread_id: ExternalId,
        child_turn_id: ExternalId,
        item_id: ExternalId,
        role: Option<ChildTextRole>,
        lifecycle: ItemLifecycle,
        tool_state: Option<ToolState>,
        payload: NormalizedPayload,
    },
    ChildTurnStatus {
        child_thread_id: ExternalId,
        child_turn_id: ExternalId,
        status: TurnState,
    },
    /// Bounded old/new bytes for the preceding `FileChangeDiff` item with the
    /// same external key. Stored as BLOBs; never serialized into the payload.
    FilePair {
        external_key: ExternalId,
        old_text: String,
        new_text: String,
    },
    Usage(NormalizedPayload),
    TurnSpend(sage_acp_protocol::usage::TurnSpendReport),
    UsageLimit(usage::UsageLimitClassification),
    TurnRunning,
    TurnTerminal(PromptTerminal),
    Absorbed,
    IgnoredDuplicate,
    IgnoredLate,
}
