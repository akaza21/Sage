use sage_acp_core::MessageFields;
use serde_json::Value;

use sage_acp_protocol::{
    codex_protocol::ChildTextRole,
    contract::RequiredText,
    intent::{ExternalId, NormalizedPayload},
    lifecycle::{ItemLifecycle, ToolState, TurnState},
};

use super::{Fields, PromptTerminal, TranslationError, usage};

pub(super) fn is_async_launch_ack(text: &str) -> bool {
    let t = text.trim();
    t.contains("Async agent launched")
        || t.contains("launched in the background")
        || (t.starts_with('{')
            && t.len() < 400
            && t.contains("\"conversationId\"")
            && !t.contains("\"report\""))
}

fn task_result(value: &Value) -> Option<&str> {
    let text = value.as_str()?.trim();
    let wrapped = text
        .split_once("<task_result>")
        .and_then(|(_, rest)| rest.rsplit_once("</task_result>"))
        .map(|(inner, _)| inner.trim())
        .filter(|inner| !inner.is_empty());
    Some(wrapped.unwrap_or(text)).filter(|text| !text.is_empty())
}

pub(super) fn extract_collaboration_output(update: &Fields) -> Option<String> {
    let stated = update.get("rawOutput").and_then(|output| {
        task_result(output).or_else(|| {
            ["result", "output", "report", "summary", "text", "message"]
                .iter()
                .find_map(|key| task_result(output.get(key)?))
        })
    });
    if let Some(text) = stated {
        return Some(text.to_owned());
    }
    let blocks: Vec<&str> = update
        .list("content")?
        .iter()
        .filter_map(|entry| task_result(block_text(entry)?))
        .collect();
    (!blocks.is_empty()).then(|| blocks.join("\n"))
}

pub(super) fn block_text(entry: &Value) -> Option<&Value> {
    entry.get("text").or_else(|| entry.pointer("/content/text"))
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

impl AdapterEvent {
    pub(super) fn item(
        external_key: ExternalId,
        lifecycle: ItemLifecycle,
        payload: NormalizedPayload,
    ) -> Self {
        Self::Item {
            external_key,
            lifecycle,
            tool_state: None,
            payload,
        }
    }
}

pub(super) fn item_key(key: impl Into<String>) -> Result<ExternalId, TranslationError> {
    Ok(RequiredText::new("externalItemId", key)?)
}
