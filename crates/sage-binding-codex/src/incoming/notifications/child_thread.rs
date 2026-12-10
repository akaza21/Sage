use serde_json::{Map, Value};

use sage_acp_protocol::intent::ExternalId;
use sage_acp_protocol::lifecycle::ItemLifecycle;
use sage_acp_protocol::lifecycle::TurnState;

use super::super::support::text;
use super::{
    CodexAdapter, IncomingEvent, IngressDisposition, IngressError, ResourceMapper, normalize_item,
};
use crate::child_transcript::ChildTranscriptError;

pub(super) fn native_id(
    item: &Map<String, Value>,
    params: &Map<String, Value>,
) -> Result<Option<ExternalId>, IngressError> {
    if item.get("type").and_then(Value::as_str) != Some("subAgentActivity") {
        return Ok(None);
    }
    item.get("agentThreadId")
        .map(|_| {
            let child = text(item, "agentThreadId", 512)?;
            if child == text(params, "threadId", 512)? {
                return Err(IngressError::Identity);
            }
            ExternalId::new("childThreadId", child.to_owned()).map_err(|_| IngressError::Identity)
        })
        .transpose()
}

pub(in crate::incoming) fn item_event<M: ResourceMapper + ?Sized>(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
    method: &str,
    mapper: &M,
) -> Result<IngressDisposition, IngressError> {
    let child = text(params, "threadId", 512)?;
    if !adapter.is_bound_child_thread(child) {
        return Ok(IngressDisposition::IgnoredLate);
    }
    let turn = text(params, "turnId", 512)?;
    let item = params
        .get("item")
        .and_then(Value::as_object)
        .ok_or(IngressError::Malformed)?;
    let item_id = text(item, "id", 512)?;
    if !matches!(
        item.get("type").and_then(Value::as_str),
        Some(
            "commandExecution"
                | "fileChange"
                | "reasoning"
                | "agentMessage"
                | "userMessage"
                | "mcpToolCall"
                | "webSearch"
                | "plan"
                | "imageView"
                | "collabAgentToolCall"
        )
    ) {
        return Ok(IngressDisposition::IgnoredLate);
    }
    let requested = if method == "item/completed" {
        ItemLifecycle::Completed
    } else {
        ItemLifecycle::Started
    };
    let kind = item.get("type").and_then(Value::as_str);
    let normalized = if kind == Some("userMessage") {
        let payload = match super::super::super::normalize_child_user_message(item) {
            Ok(payload) => payload,
            Err(ChildTranscriptError::Capacity) => clipped_child_user_message(item)?,
            Err(_) => return Err(IngressError::Malformed),
        };
        Some((payload, None, None))
    } else {
        normalize_item(item, requested, mapper)?
    };
    let Some((payload, tool_state, terminal)) = normalized else {
        return Ok(IngressDisposition::IgnoredLate);
    };
    Ok(IncomingEvent::ChildLiveItem {
        child_thread_id: ExternalId::new("childThreadId", child.to_owned())
            .map_err(|_| IngressError::Identity)?,
        child_turn_id: ExternalId::new("childTurnId", turn.to_owned())
            .map_err(|_| IngressError::Identity)?,
        item_id: ExternalId::new("childItemId", item_id.to_owned())
            .map_err(|_| IngressError::Identity)?,
        role: match kind {
            Some("userMessage") => Some(sage_acp_protocol::codex_protocol::ChildTextRole::User),
            Some("agentMessage") => {
                Some(sage_acp_protocol::codex_protocol::ChildTextRole::Assistant)
            }
            _ => None,
        },
        lifecycle: terminal.unwrap_or(requested),
        tool_state,
        payload,
    }
    .into())
}

pub(in crate::incoming) fn turn_completed(
    adapter: &CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let child = text(params, "threadId", 512)?;
    if !adapter.is_bound_child_thread(child) {
        return Ok(IngressDisposition::IgnoredLate);
    }
    let turn = params
        .get("turn")
        .and_then(Value::as_object)
        .ok_or(IngressError::Malformed)?;
    let status = match text(turn, "status", 32)? {
        "completed" => TurnState::Completed,
        "interrupted" => TurnState::Interrupted,
        "failed" => TurnState::Failed,
        _ => {
            super::super::record_unprojected("turn/completed");
            return Ok(IngressDisposition::IgnoredLate);
        }
    };
    Ok(IncomingEvent::ChildTurnStatus {
        child_thread_id: ExternalId::new("childThreadId", child.to_owned())
            .map_err(|_| IngressError::Identity)?,
        child_turn_id: ExternalId::new("childTurnId", text(turn, "id", 512)?.to_owned())
            .map_err(|_| IngressError::Identity)?,
        status,
    }
    .into())
}

fn clipped_child_user_message(
    item: &Map<String, Value>,
) -> Result<sage_acp_protocol::intent::NormalizedPayload, IngressError> {
    use sage_acp_core::TRUNCATED_PAYLOAD_SUFFIX;
    use sage_acp_protocol::{contract::SafeText, intent::NormalizedPayload};

    const MAX_CLIPPED_USER_BYTES: usize = 16_000;
    let content = item
        .get("content")
        .and_then(Value::as_array)
        .ok_or(IngressError::Malformed)?;
    let mut clipped = String::new();
    for part in content.iter().take(64) {
        let object = part.as_object().ok_or(IngressError::Malformed)?;
        if object.get("type").and_then(Value::as_str) == Some("text") {
            let chunk = object
                .get("text")
                .and_then(Value::as_str)
                .ok_or(IngressError::Malformed)?;
            if chunk.contains('\0') {
                return Err(IngressError::Content);
            }
            if !clipped.is_empty() && clipped.len() < MAX_CLIPPED_USER_BYTES {
                clipped.push('\n');
            }
            let remaining = MAX_CLIPPED_USER_BYTES.saturating_sub(clipped.len());
            if remaining == 0 {
                break;
            }
            let mut end = chunk.len().min(remaining);
            while end > 0 && !chunk.is_char_boundary(end) {
                end -= 1;
            }
            clipped.push_str(&chunk[..end]);
            if end < chunk.len() {
                break;
            }
        }
    }
    if !clipped.ends_with(TRUNCATED_PAYLOAD_SUFFIX) {
        clipped.push_str(TRUNCATED_PAYLOAD_SUFFIX);
    }
    tracing::warn!("Clipped oversized Codex child userMessage content to keep session alive");
    Ok(NormalizedPayload::Text {
        text: SafeText::new("text", clipped).map_err(|_| IngressError::Content)?,
    })
}
