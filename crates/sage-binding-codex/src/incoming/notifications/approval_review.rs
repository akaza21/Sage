use serde_json::{Map, Value};

use sage_acp_core::clip_display;
use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    declared_test::CommandActivity,
    intent::{NormalizedPayload, ToolCategory, ToolExecution},
    lifecycle::{ItemLifecycle, TerminalUpdate, ToolState},
};

use super::super::{
    CodexAdapter, IncomingEvent, IngressDisposition, IngressError, ItemUpdateMode,
    support::{identity, text},
};
use super::notices::{human, informational_session};
use crate::incoming::requests::approval_text::file_names;
use crate::state::ExternalKind;

const LINE_BYTES: usize = 240;

pub(super) fn approval_review(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    if informational_session(adapter, params)?.is_none() {
        return Ok(IngressDisposition::IgnoredLate);
    }
    let review = params.get("review").and_then(Value::as_object);
    let verdict = match field(review, "status") {
        Some("approved") => "approved",
        Some("denied") => "denied",
        Some("timedOut") => "ran out of time",
        _ => return Ok(IngressDisposition::IgnoredLate),
    };
    let (Ok(review_id), Ok(turn)) = (text(params, "reviewId", 512), text(params, "turnId", 512))
    else {
        return Ok(IngressDisposition::IgnoredLate);
    };
    if adapter.turn_is_terminal(turn) {
        return Ok(IngressDisposition::IgnoredLate);
    }
    let risk = match field(review, "riskLevel") {
        Some(risk @ ("low" | "medium" | "high" | "critical")) => format!(" (risk: {risk})"),
        _ => String::new(),
    };
    let line = format!(
        "Codex's reviewer {verdict}{risk}: {}",
        subject(adapter, params)
    );
    let external = format!("approval-review-{review_id}");
    let lifecycle = ItemLifecycle::Completed;
    if adapter
        .accept_item_terminal(turn, &external, lifecycle)
        .map_err(identity)?
        != TerminalUpdate::Apply
    {
        return Ok(IngressDisposition::DuplicateTerminal);
    }
    Ok(IncomingEvent::Item {
        id: adapter
            .scoped_in_turn(ExternalKind::Item, turn, &external)
            .map_err(identity)?,
        lifecycle,
        tool_state: Some(ToolState::Completed),
        payload: NormalizedPayload::ToolCall {
            category: ToolCategory::Think,
            label: SafeText::new("toolLabel", clip_display(&line, LINE_BYTES))
                .map_err(|_| IngressError::Content)?,
            input_summary: None,
            output_summary: None,
            locations: BoundedVec::default(),
            command_activity: CommandActivity::Ordinary,
            execution: ToolExecution::default(),
        },
        update_mode: ItemUpdateMode::Replace,
    }
    .into())
}

fn subject(adapter: &CodexAdapter, params: &Map<String, Value>) -> String {
    let action = params.get("action").and_then(Value::as_object);
    let target = params.get("targetItemId").and_then(Value::as_str);
    let named = |key| action.and_then(|action| human(action, key));
    let (shown, otherwise) = match field(action, "type") {
        Some("command" | "execve") => (
            target.and_then(|item| adapter.shown_command(item)),
            "a command",
        ),
        Some("applyPatch") => (
            (params.get("threadId").and_then(Value::as_str))
                .zip(target)
                .and_then(|(thread, item)| adapter.files_awaiting_approval(thread, item))
                .map(file_names),
            "a file change",
        ),
        Some("networkAccess") => (
            named("host").map(|host| format!("network access to {host}")),
            "network access",
        ),
        Some("mcpToolCall") => (named("toolName"), "an MCP tool call"),
        Some("requestPermissions") => (None, "more permissions"),
        _ => (None, "a request"),
    };
    shown
        .map(|shown| shown.lines().collect::<Vec<_>>().join(", "))
        .filter(|shown| !shown.is_empty() && !shown.contains("[redacted]"))
        .unwrap_or_else(|| otherwise.to_owned())
}

fn field<'a>(object: Option<&'a Map<String, Value>>, key: &str) -> Option<&'a str> {
    object?.get(key)?.as_str()
}
