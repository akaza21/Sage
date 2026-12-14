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

fn unwrap_task_result_xml(text: &str) -> &str {
    let trimmed = text.trim();
    if let Some(open) = trimmed.find("<task_result>")
        && let Some(close) = trimmed[open + 13..].rfind("</task_result>")
    {
        let inner = trimmed[open + 13..open + 13 + close].trim();
        if !inner.is_empty() {
            return inner;
        }
    }
    trimmed
}

pub(super) fn extract_collaboration_output(update: &Map<String, Value>) -> Option<String> {
    if let Some(t) = update
        .get("rawOutput")
        .and_then(Value::as_str)
        .map(unwrap_task_result_xml)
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
                    .map(unwrap_task_result_xml)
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
                .map(unwrap_task_result_xml)
                .filter(|t| !t.is_empty())
        })
        .collect();
    (!joined.is_empty()).then(|| joined.join("\n"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdapterEvent {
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
    FilePair {
        external_key: ExternalId,
        old_text: String,
        new_text: String,
    },
    Usage(NormalizedPayload),
    TurnSpend(sage_acp_protocol::usage::TurnSpendReport),
    UsageLimit(usage::UsageLimitClassification),
    Session(sage_acp_protocol::intent::session_event::SessionScopedEvent),
    TurnRunning,
    TurnTerminal(PromptTerminal),
    Absorbed,
    IgnoredDuplicate,
    IgnoredLate,
}
