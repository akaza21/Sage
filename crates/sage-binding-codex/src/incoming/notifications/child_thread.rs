use serde_json::{Map, Value};

use sage_acp_protocol::intent::ExternalId;
use sage_acp_protocol::lifecycle::ItemLifecycle;
use sage_acp_protocol::lifecycle::TurnState;

use super::super::{files_to_approve, support::text};
use super::{
    CodexAdapter, IncomingEvent, IngressDisposition, IngressError, ResourceMapper, normalize_item,
    record_unprojected,
};
use crate::child_transcript::ChildTranscriptError;

pub(super) fn native_id(
    item: &Map<String, Value>,
    params: &Map<String, Value>,
) -> Result<Option<ExternalId>, IngressError> {
    if item.get("type").and_then(Value::as_str) != Some("subAgentActivity") {
        return Ok(None);
    }
    let Some(child) = item
        .get("agentThreadId")
        .filter(|value| !value.is_null())
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty() && value.len() <= 512 && !value.contains('\0'))
    else {
        return Ok(None);
    };
    if child == text(params, "threadId", 512)? {
        return Err(IngressError::Identity);
    }
    Ok(Some(
        ExternalId::new("childThreadId", child.to_owned()).map_err(|_| IngressError::Identity)?,
    ))
}

pub(in crate::incoming) fn note_files_to_approve<M: ResourceMapper + ?Sized>(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
    method: &str,
    mapper: &M,
) {
    if let Some(item) = params.get("item").and_then(Value::as_object)
        && item.get("type").and_then(Value::as_str) == Some("fileChange")
        && let (Ok(thread), Ok(id)) = (text(params, "threadId", 512), text(item, "id", 512))
    {
        let files = (method == "item/started")
            .then(|| files_to_approve(item, &mapper.lexical_roots()))
            .flatten();
        adapter.note_files_awaiting_approval(thread, id, files);
    }
}

pub(in crate::incoming) fn item_event<M: ResourceMapper + ?Sized>(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
    method: &str,
    mapper: &M,
) -> Result<IngressDisposition, IngressError> {
    let Ok(child) = text(params, "threadId", 512) else {
        record_unprojected(method);
        return Ok(IngressDisposition::IgnoredLate);
    };
    if !adapter.is_bound_child_thread(child) {
        return Ok(IngressDisposition::IgnoredLate);
    }
    let Ok(turn) = text(params, "turnId", 512) else {
        record_unprojected(method);
        return Ok(IngressDisposition::IgnoredLate);
    };
    let Some(item) = params.get("item").and_then(Value::as_object) else {
        record_unprojected(method);
        return Ok(IngressDisposition::IgnoredLate);
    };
    let Ok(item_id) = text(item, "id", 512) else {
        record_unprojected(method);
        return Ok(IngressDisposition::IgnoredLate);
    };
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
            Err(ChildTranscriptError::Capacity) => match clipped_child_user_message(item) {
                Some(payload) => payload,
                None => {
                    record_unprojected(method);
                    return Ok(IngressDisposition::IgnoredLate);
                }
            },
            Err(_) => {
                record_unprojected(method);
                return Ok(IngressDisposition::IgnoredLate);
            }
        };
        Some((payload, None, None))
    } else {
        match normalize_item(item, requested, mapper) {
            Ok(normalized) => normalized,
            Err(IngressError::Malformed) => {
                record_unprojected(method);
                return Ok(IngressDisposition::IgnoredLate);
            }
            Err(error) => return Err(error),
        }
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
    let Ok(child) = text(params, "threadId", 512) else {
        record_unprojected("turn/completed");
        return Ok(IngressDisposition::IgnoredLate);
    };
    if !adapter.is_bound_child_thread(child) {
        return Ok(IngressDisposition::IgnoredLate);
    }
    let Some(turn) = params.get("turn").and_then(Value::as_object) else {
        record_unprojected("turn/completed");
        return Ok(IngressDisposition::IgnoredLate);
    };
    let status = match text(turn, "status", 32).ok() {
        Some("completed") => TurnState::Completed,
        Some("interrupted") => TurnState::Interrupted,
        Some("failed") => TurnState::Failed,
        _ => {
            record_unprojected("turn/completed");
            return Ok(IngressDisposition::IgnoredLate);
        }
    };
    let Ok(turn_id) = text(turn, "id", 512) else {
        record_unprojected("turn/completed");
        return Ok(IngressDisposition::IgnoredLate);
    };
    Ok(IncomingEvent::ChildTurnStatus {
        child_thread_id: ExternalId::new("childThreadId", child.to_owned())
            .map_err(|_| IngressError::Identity)?,
        child_turn_id: ExternalId::new("childTurnId", turn_id.to_owned())
            .map_err(|_| IngressError::Identity)?,
        status,
    }
    .into())
}

fn clipped_child_user_message(
    item: &Map<String, Value>,
) -> Option<sage_acp_protocol::intent::NormalizedPayload> {
    use sage_acp_core::TRUNCATED_PAYLOAD_SUFFIX;
    use sage_acp_protocol::{contract::SafeText, intent::NormalizedPayload};

    const MAX_CLIPPED_USER_BYTES: usize = 16_000;
    let content = item.get("content").and_then(Value::as_array)?;
    let mut clipped = String::new();
    for part in content.iter().take(64) {
        let Some(object) = part.as_object() else {
            continue;
        };
        if object.get("type").and_then(Value::as_str) == Some("text") {
            let Some(chunk) = object
                .get("text")
                .and_then(Value::as_str)
                .filter(|chunk| !chunk.contains('\0'))
            else {
                continue;
            };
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
    Some(NormalizedPayload::Text {
        text: SafeText::new("text", clipped).ok()?,
        phase: None,
    })
}
