use serde_json::Value;

use sage_acp_core::{MessageFields, normalized_label_text, normalized_text};
use sage_acp_protocol::{
    contract::{BoundedVec, RequiredText, SafeText},
    intent::{
        ExternalId, MAX_PLAN_ENTRIES, NormalizedPayload, NormalizedPlanEntry, NormalizedPlanState,
        PermissionOptionKind, SafeResourceLocation, ToolCategory,
    },
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::limits::{COMMAND_RESOURCE_LIMIT, LIMITS};

use super::events::item_key;
use super::{AdapterEvent, Fields, TranslationError};
use crate::profile::StandardAcpProfile;

const PERMISSION_ENVELOPE_BYTES: usize = 512;

pub(super) type Locations = BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>;

pub(super) fn first_field<'a>(map: &'a Fields, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|key| map.get(*key))
}

pub(super) fn first_string<'a>(map: &'a Fields, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| map.text(key))
}

pub(super) fn first_text<'a>(map: &'a Fields, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| filled(map.text(key)?))
}

pub(super) fn filled(text: &str) -> Option<&str> {
    Some(text.trim()).filter(|text| !text.is_empty())
}

pub(super) fn fits_permission_payload(summary: &str) -> bool {
    escaped_bytes(summary).is_some_and(|escaped| {
        escaped.saturating_add(PERMISSION_ENVELOPE_BYTES)
            <= LIMITS.wire.permission_payload_bytes as usize
    })
}

fn escaped_bytes(value: &str) -> Option<usize> {
    value.chars().try_fold(0usize, |total, character| {
        let width = match character {
            '"' | '\\' | '\u{8}' | '\u{9}' | '\u{a}' | '\u{c}' | '\u{d}' => 2,
            '\u{0}'..='\u{1f}' => 6,
            other => other.len_utf8(),
        };
        total.checked_add(width)
    })
}

pub(super) fn always_allow_warning(
    profile: &StandardAcpProfile,
    params: &Fields,
) -> Option<SafeText<2048>> {
    let key = profile.always_allow_warning_key?;
    let warning = params
        .list("options")?
        .iter()
        .filter(|option| option["kind"] == "allow_always")
        .find_map(|option| option.get("_meta")?.get(key))?;
    let text = ["message", "title"]
        .into_iter()
        .filter_map(|field| warning.text(field))
        .find(|text| !text.trim().is_empty())?;
    normalized_label_text(
        "alwaysAllowWarning",
        &format!("If you allow similar actions: {text}"),
    )
    .ok()
}

pub(super) fn offered_option_kinds(
    params: &Fields,
) -> Result<Option<BoundedVec<PermissionOptionKind, 8>>, TranslationError> {
    let Some(options) = params.list("options") else {
        return Ok(None);
    };
    if options.len() > 8 {
        return Err(TranslationError::PermissionLimit);
    }
    let kinds = options.iter().filter_map(option_kind).collect();
    Ok(Some(BoundedVec::new("permissionOptionKinds", kinds)?))
}

fn option_kind(option: &Value) -> Option<PermissionOptionKind> {
    option
        .text("optionId")
        .filter(|id| !id.is_empty() && id.len() <= 64)?;
    let stated = option
        .text("kind")
        .filter(|kind| !kind.is_empty())
        .or_else(|| option.text("name"))
        .filter(|text| text.len() <= 64)?;
    match stated.to_ascii_lowercase().as_str() {
        "allow_once" | "allow" | "allow once" => Some(PermissionOptionKind::AllowOnce),
        "allow_always" | "allow always" => Some(PermissionOptionKind::AllowAlways),
        "reject_once" | "deny" | "reject" | "reject once" => Some(PermissionOptionKind::RejectOnce),
        "reject_always" | "deny always" | "reject always" => {
            Some(PermissionOptionKind::RejectAlways)
        }
        _ => None,
    }
}

pub(super) fn plan_event(
    update: &Fields,
    external_key: ExternalId,
) -> Result<AdapterEvent, TranslationError> {
    let entries = update
        .list("entries")
        .ok_or(TranslationError::MalformedFrame)?;
    if entries.len() > MAX_PLAN_ENTRIES {
        return Err(TranslationError::PlanLimit);
    }
    let steps = entries.iter().map(|entry| {
        let content = string(entry, "content")?;
        let state = plan_state(entry.text("status").unwrap_or("pending"))
            .ok_or(TranslationError::MalformedFrame)?;
        Ok(NormalizedPlanEntry {
            label: normalized_text("planEntry", content)?,
            state,
        })
    });
    let payload = plan_entries(steps.collect::<Result<_, TranslationError>>()?)?;
    Ok(AdapterEvent::item(
        external_key,
        ItemLifecycle::Streaming,
        payload,
    ))
}

pub(super) fn plan_entries(
    entries: Vec<NormalizedPlanEntry>,
) -> Result<NormalizedPayload, TranslationError> {
    Ok(NormalizedPayload::PlanEntries {
        entries: BoundedVec::new("planEntries", entries)?,
    })
}

pub(super) fn plan_state(status: &str) -> Option<NormalizedPlanState> {
    match status {
        "pending" => Some(NormalizedPlanState::Pending),
        "in_progress" | "inProgress" => Some(NormalizedPlanState::InProgress),
        "completed" => Some(NormalizedPlanState::Completed),
        "failed" => Some(NormalizedPlanState::Failed),
        "cancelled" | "skipped" => Some(NormalizedPlanState::Skipped),
        _ => None,
    }
}

pub(super) fn unsupported_event(
    kind: &str,
    summary: &str,
    turn_scope: Option<&str>,
) -> Result<AdapterEvent, TranslationError> {
    Ok(AdapterEvent::item(
        turn_scoped_key(&format!("unsupported:{kind}"), turn_scope)?,
        ItemLifecycle::Unsupported,
        NormalizedPayload::Unsupported {
            external_kind: SafeText::new("externalKind", kind)?,
            summary: SafeText::new("unsupportedSummary", summary)?,
        },
    ))
}

pub(super) fn turn_scoped_key(
    base: &str,
    turn_scope: Option<&str>,
) -> Result<ExternalId, TranslationError> {
    match turn_scope {
        Some(scope) => item_key(format!("{base}:{scope}")),
        None => item_key(base),
    }
}

pub(super) fn category_label(
    profile: &'static StandardAcpProfile,
    category: ToolCategory,
) -> &'static str {
    match category {
        ToolCategory::Read => "File tool",
        ToolCategory::Edit => "Diff tool",
        ToolCategory::Create => "Create tool",
        ToolCategory::Delete => "Delete tool",
        ToolCategory::Move => "Move tool",
        ToolCategory::List => "List tool",
        ToolCategory::Execute => "Command tool",
        ToolCategory::Search => "Search tool",
        ToolCategory::Fetch => "Web tool",
        ToolCategory::WebSearch => "Web search",
        ToolCategory::ImageView => "Image view",
        ToolCategory::Think => "Thinking tool",
        ToolCategory::SwitchMode => "Mode switch",
        ToolCategory::Mcp => "MCP tool",
        ToolCategory::Extension => "Extension tool",
        ToolCategory::Subagent => "Nested activity",
        ToolCategory::Other => profile.other_tool_label,
    }
}

pub(super) fn parse_tool_state(
    value: Option<&Value>,
    default: ToolState,
) -> Result<ToolState, TranslationError> {
    match value.and_then(Value::as_str) {
        None => Ok(default),
        Some("pending") => Ok(ToolState::Pending),
        Some("in_progress") => Ok(ToolState::InProgress),
        Some("completed") => Ok(ToolState::Completed),
        Some("failed") => Ok(ToolState::Failed),
        Some("cancelled" | "canceled") => Ok(ToolState::Cancelled),
        _ => Err(TranslationError::UnknownToolState),
    }
}

pub(super) fn transition_tool(current: ToolState, next: ToolState) -> Result<(), TranslationError> {
    match (current.can_transition_to(next), current.is_terminal()) {
        (true, _) => Ok(()),
        (false, true) => Err(TranslationError::TerminalConflict),
        (false, false) => Err(TranslationError::InvalidToolTransition),
    }
}

pub(super) fn lifecycle_for_tool(state: ToolState) -> ItemLifecycle {
    match state {
        ToolState::Pending => ItemLifecycle::Started,
        ToolState::InProgress | ToolState::WaitingForApproval => ItemLifecycle::Streaming,
        ToolState::Completed | ToolState::Declined => ItemLifecycle::Completed,
        ToolState::Failed => ItemLifecycle::Failed,
        ToolState::Cancelled => ItemLifecycle::Cancelled,
    }
}

pub(super) fn rpc_id(value: Option<&Value>) -> Result<ExternalId, TranslationError> {
    let value = match value {
        Some(Value::String(value)) => value.clone(),
        Some(Value::Number(value)) => value.to_string(),
        _ => return Err(TranslationError::MalformedFrame),
    };
    RequiredText::new("requestId", value).map_err(Into::into)
}

pub(super) fn object<'a>(parent: &'a Value, key: &str) -> Result<&'a Fields, TranslationError> {
    parent.object(key).ok_or(TranslationError::MalformedFrame)
}

pub(super) fn string<'a>(
    object: &'a impl MessageFields,
    key: &str,
) -> Result<&'a str, TranslationError> {
    object.text(key).ok_or(TranslationError::MalformedFrame)
}

pub(super) fn text_bytes<const N: usize>(text: Option<&SafeText<N>>) -> usize {
    text.map_or(0, |text| text.as_str().len())
}
