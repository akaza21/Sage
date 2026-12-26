use std::borrow::Cow;

use sage_acp_core::MessageFields;
use serde_json::{Map, Value};

use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    declared_test::CommandActivity,
    intent::{NormalizedPayload, SafeResourceLocation, ToolCategory, ToolExecution},
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::limits::COMMAND_RESOURCE_LIMIT;
use sage_core::text::clip_utf8;

use super::super::{
    IngressError,
    support::{sanitize, sanitize_tool_text, unsupported},
};
use super::ItemNormalization;
use sage_images::admit::ImageAdmitError;

const COMMAND_LABEL_CHARS: usize = 200;
const COMMAND_LABEL_BYTES: usize = 500;
const ITEM_SUMMARY_BYTES: usize = 65_536;

pub(super) type ToolLocations = BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>;

pub(super) struct ToolRow<'a> {
    pub category: ToolCategory,
    pub label: &'a str,
    pub tool_state: ToolState,
    pub input_summary: Option<String>,
    pub output_summary: Option<String>,
    pub locations: ToolLocations,
    pub command_activity: CommandActivity,
    pub execution: ToolExecution,
}

impl<'a> ToolRow<'a> {
    pub(super) fn new(category: ToolCategory, label: &'a str, tool_state: ToolState) -> Self {
        Self {
            category,
            label,
            tool_state,
            input_summary: None,
            output_summary: None,
            locations: BoundedVec::default(),
            command_activity: CommandActivity::Ordinary,
            execution: ToolExecution::default(),
        }
    }

    pub(super) fn build(self) -> Result<ItemNormalization, IngressError> {
        let payload = NormalizedPayload::ToolCall {
            execution: self.execution,
            category: self.category,
            label: SafeText::new("toolLabel", self.label)?,
            input_summary: self
                .input_summary
                .map(|value| SafeText::new("toolInput", value))
                .transpose()?,
            output_summary: self
                .output_summary
                .map(|value| SafeText::new("toolOutput", value))
                .transpose()?,
            locations: self.locations,
            command_activity: self.command_activity,
        };
        Ok((
            payload,
            Some(self.tool_state),
            terminal_lifecycle(self.tool_state),
        ))
    }
}

pub(super) fn one_location(
    location: Option<SafeResourceLocation>,
) -> Result<ToolLocations, IngressError> {
    Ok(BoundedVec::new(
        "toolLocations",
        location.into_iter().collect(),
    )?)
}

pub(super) fn bounded_label(value: Option<&str>, fallback: &str) -> String {
    let value = value.filter(|value| !value.is_empty()).unwrap_or(fallback);
    let limit = value
        .char_indices()
        .take(COMMAND_LABEL_CHARS)
        .map(|(index, character)| index + character.len_utf8())
        .take_while(|end| *end <= COMMAND_LABEL_BYTES)
        .last()
        .unwrap_or_default();
    if limit == value.len() {
        return value.to_owned();
    }
    let mut label = value[..limit].to_owned();
    label.push('…');
    label
}

pub(super) fn bounded_summary(value: &str) -> Option<String> {
    bounded(value, sanitize)
}

pub(super) fn bounded_output_summary(value: &str) -> Option<String> {
    bounded(value, sanitize_tool_text)
}

fn bounded(value: &str, redact: fn(&str) -> String) -> Option<String> {
    (value.len() <= ITEM_SUMMARY_BYTES)
        .then(|| redact(value))
        .filter(|value| !value.is_empty() && value.len() <= ITEM_SUMMARY_BYTES)
}

pub(super) fn bounded_command_summary(value: &str) -> String {
    clip_utf8(value, ITEM_SUMMARY_BYTES).to_owned()
}

pub(crate) fn parse_tool_state(status: &str) -> Option<ToolState> {
    match status {
        "inProgress" => Some(ToolState::InProgress),
        "completed" => Some(ToolState::Completed),
        "failed" => Some(ToolState::Failed),
        "declined" => Some(ToolState::Declined),
        "cancelled" | "canceled" => Some(ToolState::Cancelled),
        _ => None,
    }
}

pub(super) fn declared_tool_state(
    item: &Map<String, Value>,
    lifecycle: ItemLifecycle,
) -> ToolState {
    let fallback = if lifecycle.is_terminal() {
        ToolState::Failed
    } else {
        ToolState::InProgress
    };
    let Some(raw) = item.text("status") else {
        return fallback;
    };
    parse_tool_state(raw).unwrap_or_else(|| {
        super::super::record_unprojected("item.status");
        fallback
    })
}

pub(super) fn lenient_tool_state(item: &Map<String, Value>, lifecycle: ItemLifecycle) -> ToolState {
    item.text("status")
        .and_then(parse_tool_state)
        .unwrap_or(if lifecycle.is_terminal() {
            ToolState::Completed
        } else {
            ToolState::InProgress
        })
}

pub(super) fn terminal_lifecycle(tool_state: ToolState) -> Option<ItemLifecycle> {
    match tool_state {
        ToolState::Completed => Some(ItemLifecycle::Completed),
        ToolState::Failed => Some(ItemLifecycle::Failed),
        ToolState::Declined => Some(ItemLifecycle::Cancelled),
        _ => None,
    }
}

pub(super) fn collaboration(item: &Map<String, Value>) -> Result<ItemNormalization, IngressError> {
    let is_call = item.text("type") == Some("collabAgentToolCall");
    let operation = if is_call {
        item.text("tool")
    } else {
        item.text("kind")
    }
    .filter(|value| {
        matches!(
            *value,
            "spawnAgent"
                | "sendInput"
                | "resumeAgent"
                | "wait"
                | "closeAgent"
                | "sendMessage"
                | "followupTask"
                | "interruptAgent"
                | "listAgents"
                | "started"
                | "interacted"
                | "interrupted"
                | "completed"
        )
    });
    let agent_key = item
        .text("agentThreadId")
        .filter(|value| !is_call && !value.is_empty() && value.len() <= 512)
        .map(|value| SafeText::new("agentKey", value))
        .transpose()?;
    let receiver_ids = item
        .list("receiverThreadIds")
        .into_iter()
        .flatten()
        .take(32)
        .filter_map(Value::as_str)
        .filter(|value| !value.is_empty() && value.len() <= 512)
        .map(|value| SafeText::new("agentKey", value))
        .collect::<Result<Vec<_>, _>>()?;
    let states = item.object("agentsStates");
    let agent_states = receiver_ids
        .iter()
        .filter_map(|id| {
            let status = states?.get(id.as_str())?.get("status")?.as_str()?;
            matches!(
                status,
                "pendingInit"
                    | "running"
                    | "interrupted"
                    | "completed"
                    | "errored"
                    | "shutdown"
                    | "notFound"
            )
            .then_some(())?;
            Some((id.clone(), SafeText::new("agentState", status).ok()?))
        })
        .collect();
    let label = if is_call {
        operation
    } else {
        subagent_name(item)
    };
    let allow_spawn_meta = is_call || operation == Some("started");
    Ok((
        NormalizedPayload::Collaboration {
            label: SafeText::new("activityLabel", label.unwrap_or("Subagent"))?,
            message: None,
            receiver_labels: BoundedVec::default(),
            operation: operation
                .map(|value| SafeText::new("operation", value))
                .transpose()?,
            agent_key,
            agent_keys: BoundedVec::new("agentKeys", receiver_ids)?,
            agent_states: BoundedVec::new("agentStates", agent_states)?,
            model: spawn_text(item, allow_spawn_meta, "model"),
            reasoning_effort: spawn_text(item, allow_spawn_meta, "reasoningEffort"),
        },
        None,
        None,
    ))
}

fn subagent_name(item: &Map<String, Value>) -> Option<&str> {
    let raw = item.text("agentPath")?;
    if raw.is_empty()
        || raw.len() > 512
        || raw
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '\\' | ':'))
    {
        return None;
    }
    if !raw.contains('/') {
        return Some(raw);
    }
    let path = raw.strip_prefix("/root/")?;
    let well_formed = path.split('/').all(|segment| {
        !matches!(segment, "" | "." | "..")
            && segment
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | ' '))
    });
    let leaf = path.rsplit('/').next()?.trim();
    (well_formed && !leaf.is_empty()).then_some(leaf)
}

fn spawn_text<const N: usize>(
    item: &Map<String, Value>,
    allow_meta: bool,
    field: &'static str,
) -> Option<SafeText<N>> {
    item.text(field)
        .filter(|value| {
            allow_meta
                && !value.is_empty()
                && value.len() <= N
                && !value.chars().any(char::is_control)
        })
        .and_then(|value| SafeText::new(field, value).ok())
}

pub(super) fn normalize_image_data_url(raw: &str) -> Cow<'_, str> {
    let trimmed = raw.trim();
    if trimmed.starts_with("data:") {
        return Cow::Borrowed(trimmed);
    }
    let mime = if trimmed.starts_with("/9j/") {
        "image/jpeg"
    } else if trimmed.starts_with("UklGR") {
        "image/webp"
    } else {
        "image/png"
    };
    Cow::Owned(format!("data:{mime};base64,{trimmed}"))
}

pub(super) fn rejected_image(
    reason: ImageAdmitError,
) -> Result<Option<ItemNormalization>, IngressError> {
    Ok(Some((
        unsupported("imageGeneration", reason.unsupported_summary())?,
        None,
        Some(ItemLifecycle::Unsupported),
    )))
}
