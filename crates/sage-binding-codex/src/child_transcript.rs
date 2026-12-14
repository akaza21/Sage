use crate::normalize_transcript_item;
use sage_acp_core::ResourceMapper;
use sage_acp_protocol::codex_protocol::{ChildItem, ChildTextRole, ChildTurn, MAX_ITEMS};
use sage_acp_protocol::{contract::SafeText, intent::NormalizedPayload, lifecycle::ItemLifecycle};
use serde_json::Value;

const MAX_WIRE_BYTES: usize = 1_048_576;
const MAX_TEXT_BYTES: usize = 16_384;

#[cfg_attr(
    not(any(test, feature = "test-support")),
    expect(unreachable_pub, reason = "re-exported for test support only")
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ChildTranscriptError {
    #[error("child transcript read was rejected")]
    Rejected,
    #[error("child transcript response is too large")]
    Capacity,
    #[error("child transcript response is malformed or incomplete")]
    Malformed,
}

use sage_acp_core::NativeSessionsPage;
pub(crate) use sage_acp_core::{NativeSessionSummary, NativeTurnsPage};

pub(crate) const TURN_PAGE: usize = 4;
pub(crate) const SESSION_PAGE: usize = 25;
const MAX_CURSOR_BYTES: usize = 1024;
const MAX_TITLE_CHARS: usize = 200;

fn page_result(wire: &[u8], request_id: u64) -> Result<Value, ChildTranscriptError> {
    if wire.len() > MAX_WIRE_BYTES {
        return Err(ChildTranscriptError::Capacity);
    }
    let mut value: Value =
        serde_json::from_slice(wire).map_err(|_| ChildTranscriptError::Malformed)?;
    if value.get("id").and_then(Value::as_u64) != Some(request_id) || value.get("method").is_some()
    {
        return Err(ChildTranscriptError::Malformed);
    }
    if let Some(error) = value.get("error") {
        return Err(
            if value.get("result").is_none()
                && error.get("code").and_then(Value::as_i64).is_some()
                && error.get("message").and_then(Value::as_str).is_some()
            {
                ChildTranscriptError::Rejected
            } else {
                ChildTranscriptError::Malformed
            },
        );
    }
    value
        .get_mut("result")
        .map(Value::take)
        .ok_or(ChildTranscriptError::Malformed)
}

fn page_cursor(result: &Value) -> Result<Option<String>, ChildTranscriptError> {
    match result.get("nextCursor") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(cursor))
            if !cursor.is_empty()
                && cursor.len() <= MAX_CURSOR_BYTES
                && !cursor.chars().any(char::is_control) =>
        {
            Ok(Some(cursor.clone()))
        }
        Some(_) => Err(ChildTranscriptError::Malformed),
    }
}

pub(crate) fn normalize_sessions_page(
    wire: &[u8],
    request_id: u64,
) -> Result<NativeSessionsPage, ChildTranscriptError> {
    let result = page_result(wire, request_id)?;
    let threads = result
        .get("data")
        .and_then(Value::as_array)
        .filter(|threads| threads.len() <= SESSION_PAGE)
        .ok_or(ChildTranscriptError::Malformed)?;
    let mut sessions = Vec::with_capacity(threads.len());
    for thread in threads {
        if thread.get("ephemeral").and_then(Value::as_bool) != Some(false)
            || !thread.get("parentThreadId").is_none_or(Value::is_null)
        {
            continue;
        }
        let title = [thread.get("name"), thread.get("preview")]
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
            .find(|text| !text.is_empty())
            .unwrap_or_else(|| "Untitled session".into());
        sessions.push(NativeSessionSummary {
            thread_id: bounded_id(thread.get("id"))?,
            title: title.chars().take(MAX_TITLE_CHARS).collect(),
            updated_at: thread
                .get("updatedAt")
                .and_then(Value::as_i64)
                .ok_or(ChildTranscriptError::Malformed)?,
        });
    }
    Ok(NativeSessionsPage {
        sessions,
        next_cursor: page_cursor(&result)?,
    })
}

pub(crate) fn normalize_turns_page<M: ResourceMapper + ?Sized>(
    wire: &[u8],
    request_id: u64,
    mapper: &M,
) -> Result<NativeTurnsPage, ChildTranscriptError> {
    let result = page_result(wire, request_id)?;
    let turns = result
        .get("data")
        .and_then(Value::as_array)
        .ok_or(ChildTranscriptError::Malformed)?;
    if turns.len() > TURN_PAGE {
        return Err(ChildTranscriptError::Capacity);
    }
    let mut total_items = 0usize;
    let mut normalized_turns = Vec::with_capacity(turns.len());
    for turn in turns {
        if turn.get("itemsView").and_then(Value::as_str) != Some("full") {
            return Err(ChildTranscriptError::Malformed);
        }
        let id = bounded_id(turn.get("id"))?;
        let status = match turn.get("status").and_then(Value::as_str) {
            Some(status @ ("completed" | "interrupted" | "failed" | "inProgress")) => status,
            _ => return Err(ChildTranscriptError::Malformed),
        };
        let items = turn
            .get("items")
            .and_then(Value::as_array)
            .ok_or(ChildTranscriptError::Malformed)?;
        total_items = total_items
            .checked_add(items.len())
            .ok_or(ChildTranscriptError::Capacity)?;
        if total_items > MAX_ITEMS {
            return Err(ChildTranscriptError::Capacity);
        }
        let mut normalized_items = Vec::with_capacity(items.len());
        for item in items {
            let id = bounded_id(item.get("id"))?;
            let lifecycle = if status == "inProgress" {
                ItemLifecycle::Started
            } else {
                ItemLifecycle::Completed
            };
            let kind = item
                .get("type")
                .and_then(Value::as_str)
                .ok_or(ChildTranscriptError::Malformed)?;
            let normalized = match kind {
                "userMessage" => Some((
                    normalize_child_user_message(
                        item.as_object().ok_or(ChildTranscriptError::Malformed)?,
                    )?,
                    None,
                    None,
                )),
                "agentMessage"
                | "plan"
                | "reasoning"
                | "commandExecution"
                | "mcpToolCall"
                | "contextCompaction"
                | "dynamicToolCall"
                | "webSearch"
                | "collabAgentToolCall"
                | "subAgentActivity"
                | "fileChange"
                | "imageGeneration"
                | "imageView"
                | "enteredReviewMode"
                | "exitedReviewMode"
                | "sleep"
                | "functionCallOutput"
                | "hookPrompt" => {
                    let object = item.as_object().ok_or(ChildTranscriptError::Malformed)?;
                    normalize_transcript_item(object, lifecycle, mapper)
                        .map_err(|_| ChildTranscriptError::Malformed)?
                }
                _ => Some((
                    NormalizedPayload::Unsupported {
                        external_kind: SafeText::new("externalKind", kind)
                            .map_err(|_| ChildTranscriptError::Malformed)?,
                        summary: SafeText::new("summary", "Native item is not projected")
                            .map_err(|_| ChildTranscriptError::Malformed)?,
                    },
                    None,
                    Some(ItemLifecycle::Unsupported),
                )),
            };
            if let Some((payload, tool_state, terminal)) = normalized {
                normalized_items.push(ChildItem {
                    id,
                    role: match kind {
                        "userMessage" => Some(ChildTextRole::User),
                        "agentMessage" => Some(ChildTextRole::Assistant),
                        _ => None,
                    },
                    observed_sequence: None,
                    lifecycle: terminal.unwrap_or(lifecycle),
                    tool_state,
                    payload,
                });
            }
        }
        normalized_turns.push(ChildTurn {
            id,
            status: status.into(),
            items: normalized_items,
        });
    }
    Ok(NativeTurnsPage {
        turns: normalized_turns,
        next_cursor: page_cursor(&result)?,
    })
}

fn bounded_id(value: Option<&Value>) -> Result<String, ChildTranscriptError> {
    let id = value
        .and_then(Value::as_str)
        .ok_or(ChildTranscriptError::Malformed)?;
    if id.is_empty() || id.len() > 512 || id.chars().any(char::is_control) {
        return Err(ChildTranscriptError::Malformed);
    }
    Ok(id.into())
}

fn bounded_text(value: Option<&Value>) -> Result<String, ChildTranscriptError> {
    let text = value
        .and_then(Value::as_str)
        .ok_or(ChildTranscriptError::Malformed)?;
    if text.len() > MAX_TEXT_BYTES {
        return Err(ChildTranscriptError::Capacity);
    }
    Ok(text.into())
}

pub(crate) fn normalize_child_user_message(
    item: &serde_json::Map<String, Value>,
) -> Result<NormalizedPayload, ChildTranscriptError> {
    let text = user_text(item)?;
    Ok(NormalizedPayload::Text {
        text: SafeText::new("text", text).map_err(|_| ChildTranscriptError::Malformed)?,
        phase: None,
    })
}

fn user_text(item: &serde_json::Map<String, Value>) -> Result<String, ChildTranscriptError> {
    let content = item
        .get("content")
        .and_then(Value::as_array)
        .ok_or(ChildTranscriptError::Malformed)?;
    if content.len() > 64 {
        return Err(ChildTranscriptError::Capacity);
    }
    let mut text = String::new();
    for part in content {
        if part.get("type").and_then(Value::as_str) == Some("text") {
            let value = bounded_text(part.get("text"))?;
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&value);
            if text.len() > MAX_TEXT_BYTES {
                return Err(ChildTranscriptError::Capacity);
            }
        }
    }
    Ok(text)
}
